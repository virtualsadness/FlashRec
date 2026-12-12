//! Analyse du PC (carte graphique, encodeurs vidéo, processeur, mémoire, écran) et réglages conseillés.
//! Tout reste sur le PC : rien n'est envoyé.

use serde::Serialize;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_DESC1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::{PCWSTR, w};

use crate::native::venc;

#[derive(Serialize, Clone, Default)]
pub struct Encoders {
    pub h264: Option<String>,
    pub hevc: Option<String>,
    pub av1: Option<String>,
}

#[derive(Serialize, Clone, Default)]
pub struct Hardware {
    pub gpu: String,
    pub vendor: String,
    pub vram_gb: f64,
    pub encoders: Encoders,
    pub cpu: String,
    pub threads: u32,
    pub ram_gb: f64,
    pub screen_w: u32,
    pub screen_h: u32,
    pub screen_hz: u32,
    /// haut | moyen | bas
    pub tier: String,
}

#[derive(Serialize, Clone)]
pub struct Reco {
    pub fps: u32,
    pub quality: String,
    pub discord_av1: bool,
    /// une phrase par réglage, dans l'ordre : fps, qualité, AV1
    pub why: Vec<String>,
}

#[derive(Serialize, Clone)]
pub struct Analysis {
    pub hw: Hardware,
    pub reco: Reco,
}

/// Carte graphique principale (celle qui a le plus de mémoire, hors carte logicielle de Windows).
fn gpu() -> (String, u32, f64) {
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return (String::new(), 0, 0.0) };
        let mut best: Option<DXGI_ADAPTER_DESC1> = None;
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & 2 != 0 || d.VendorId == 0x1414 {
                continue; // carte logicielle (Microsoft Basic Render)
            }
            if best.is_none_or(|b| d.DedicatedVideoMemory > b.DedicatedVideoMemory) {
                best = Some(d);
            }
        }
        match best {
            Some(d) => {
                let n = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
                (String::from_utf16_lossy(&d.Description[..n]).trim().to_string(), d.VendorId, d.DedicatedVideoMemory as f64 / 1_073_741_824.0)
            }
            None => (String::new(), 0, 0.0),
        }
    }
}

fn encoder(out: windows::core::GUID) -> Option<String> {
    unsafe {
        venc::enum_mfts(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, MFMediaType_Video, MFVideoFormat_NV12, out)
            .first()
            .map(venc::friendly)
    }
}

fn cpu() -> String {
    unsafe {
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        let r = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut len),
        );
        if r.is_err() {
            return String::new();
        }
        let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..n]).replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
        name.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

fn ram_gb() -> f64 {
    unsafe {
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut m).is_ok() { m.ullTotalPhys as f64 / 1_073_741_824.0 } else { 0.0 }
    }
}

/// Écran principal : taille et fréquence.
fn screen() -> (u32, u32, u32) {
    unsafe {
        let mut d = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        if EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut d).as_bool() {
            (d.dmPelsWidth, d.dmPelsHeight, d.dmDisplayFrequency)
        } else {
            (1920, 1080, 60)
        }
    }
}

/// Puissance de la carte graphique, d'après son nom (puis sa mémoire si le nom n'est pas connu).
fn tier(name: &str, vendor: u32, vram: f64, has_hw: bool) -> &'static str {
    if !has_hw {
        return "bas";
    }
    let n = name.to_lowercase();
    let num = |prefix: &str| -> Option<u32> {
        let i = n.find(prefix)? + prefix.len();
        let d: String = n[i..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
        d.parse().ok()
    };
    match vendor {
        0x10de => {
            if let Some(v) = num("rtx") {
                // RTX 2050/3050 : entrée de gamme
                return if v % 100 <= 50 && v >= 2000 { "moyen" } else { "haut" };
            }
            if let Some(v) = num("gtx") {
                return if v >= 1060 { "moyen" } else { "bas" };
            }
        }
        0x1002 => {
            if let Some(v) = num("rx") {
                return match v {
                    7600..=9999 => "haut",
                    6600..=7599 => "haut",
                    5500..=6599 => "moyen",
                    _ => "bas",
                };
            }
            if n.contains("vega") || n.contains("radeon(tm) graphics") || n.contains("radeon graphics") {
                return "bas"; // carte intégrée au processeur
            }
        }
        0x8086 => {
            if n.contains("arc") {
                return if n.contains("a3") { "moyen" } else { "haut" };
            }
            return "bas"; // Intel UHD / Iris (intégrée)
        }
        _ => {}
    }
    if vram >= 8.0 {
        "haut"
    } else if vram >= 4.0 {
        "moyen"
    } else {
        "bas"
    }
}

pub fn analyse() -> Analysis {
    venc::mf_start();
    let (gpu, vendor_id, vram_gb) = gpu();
    let encoders = Encoders { h264: encoder(MFVideoFormat_H264), hevc: encoder(MFVideoFormat_HEVC), av1: encoder(MFVideoFormat_AV1) };
    let (screen_w, screen_h, screen_hz) = screen();
    let threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
    let t = tier(&gpu, vendor_id, vram_gb, encoders.h264.is_some());
    let vendor = match vendor_id {
        0x10de => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        _ => "",
    };
    let hw = Hardware {
        gpu,
        vendor: vendor.into(),
        vram_gb,
        encoders,
        cpu: cpu(),
        threads,
        ram_gb: ram_gb(),
        screen_w,
        screen_h,
        screen_hz,
        tier: t.into(),
    };
    let reco = recommend(&hw);
    Analysis { hw, reco }
}

pub fn recommend(hw: &Hardware) -> Reco {
    let big_screen = hw.screen_w as u64 * hw.screen_h as u64 > 2560 * 1440;
    let weak_cpu = hw.threads <= 4;
    let mut why = Vec::new();
    let fps = if hw.encoders.h264.is_none() {
        why.push("Pas d'encodeur vidéo sur ta carte graphique : Windows encode avec le processeur, limité à 30 i/s.".to_string());
        30
    } else if hw.tier == "bas" || hw.screen_hz < 60 {
        why.push("30 i/s : ta carte graphique est légère, ça évite de faire baisser les FPS en jeu.".to_string());
        30
    } else if weak_cpu && hw.tier != "haut" {
        why.push("30 i/s : ton processeur a peu de cœurs, ça garde le jeu fluide.".to_string());
        30
    } else {
        why.push(if hw.screen_hz >= 120 && hw.tier == "haut" {
            "60 i/s : fluide et sans impact sur le jeu. 120 ou 144 i/s sont possibles mais doublent le poids des clips.".to_string()
        } else {
            "60 i/s : fluide, et ta carte graphique encode sans effort.".to_string()
        });
        60
    };
    let quality = if hw.tier == "bas" || (hw.tier == "moyen" && big_screen) {
        why.push("Qualité équilibrée : fichiers plus légers, moins de travail pour ta carte.".to_string());
        "balanced"
    } else {
        why.push("Qualité haute : image nette, poids raisonnable.".to_string());
        "high"
    };
    let discord_av1 = hw.encoders.av1.is_some();
    why.push(if discord_av1 {
        "Format AV1 pour Discord : ta carte sait l'encoder, 1080p 60 i/s dans 10 Mo.".to_string()
    } else {
        "Format H.264 pour Discord : ta carte ne sait pas encoder l'AV1.".to_string()
    });
    Reco { fps, quality: quality.into(), discord_av1, why }
}

#[cfg(test)]
mod tests {
    use super::tier;
    #[test]
    fn niveaux_des_cartes() {
        let cas = [
            ("NVIDIA GeForce RTX 5060 Ti", 0x10de, 8.0, "haut"),
            ("NVIDIA GeForce RTX 4090", 0x10de, 24.0, "haut"),
            ("NVIDIA GeForce RTX 3050 Laptop GPU", 0x10de, 4.0, "moyen"),
            ("NVIDIA GeForce RTX 2060", 0x10de, 6.0, "haut"),
            ("NVIDIA GeForce GTX 1660 SUPER", 0x10de, 6.0, "moyen"),
            ("NVIDIA GeForce GTX 1050 Ti", 0x10de, 4.0, "bas"),
            ("AMD Radeon RX 7800 XT", 0x1002, 16.0, "haut"),
            ("AMD Radeon RX 6600", 0x1002, 8.0, "haut"),
            ("AMD Radeon RX 5500 XT", 0x1002, 8.0, "moyen"),
            ("AMD Radeon RX 580", 0x1002, 8.0, "bas"),
            ("AMD Radeon(TM) Graphics", 0x1002, 0.5, "bas"),
            ("Intel(R) Arc(TM) A770 Graphics", 0x8086, 16.0, "haut"),
            ("Intel(R) Arc(TM) A380 Graphics", 0x8086, 6.0, "moyen"),
            ("Intel(R) UHD Graphics 630", 0x8086, 0.1, "bas"),
            ("Carte inconnue", 0x1234, 12.0, "haut"),
        ];
        for (n, v, m, t) in cas {
            assert_eq!(tier(n, v, m, true), t, "{n}");
        }
        assert_eq!(tier("NVIDIA GeForce RTX 4090", 0x10de, 24.0, false), "bas");
    }
}
