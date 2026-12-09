//! Capture d'écran PNG de ce qui est filmé (écran ou fenêtre de l'appli), copiée dans le presse-papiers.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

use crate::native::capture::{Capture, Gpu};
use crate::native::image;

static BUSY: Mutex<()> = Mutex::new(());

/// Une image de la fenêtre (ou de l'écran), par la capture de Windows, sans le curseur.
fn grab(hwnd: isize, monitor: u64) -> Result<(Vec<u8>, u32, u32), String> {
    crate::audio::wasapi::co_init();
    let gpu = Gpu::new().map_err(|e| e.to_string())?;
    let mut cap = Capture::new(&gpu, hwnd, monitor as usize, false).map_err(|e| e.to_string())?;
    if !cap.first(1500).map_err(|e| e.to_string())? {
        return Err("aucune image reçue".into());
    }
    // 2e image : la toute première peut être incomplète le temps que la capture démarre
    std::thread::sleep(std::time::Duration::from_millis(40));
    let _ = cap.grab();
    gpu.read_bgra(cap.tex.as_ref().unwrap()).map_err(|e| e.to_string())
}

pub fn take(folder: &Path, hwnd: isize, monitor: u64) -> Result<PathBuf, String> {
    let Ok(_g) = BUSY.try_lock() else { return Err(String::new()) };
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
    let mut out = folder.join(format!("Capture {stamp}.png"));
    let mut n = 2;
    while out.exists() {
        out = folder.join(format!("Capture {stamp} ({n}).png"));
        n += 1;
    }
    let mut last = String::new();
    let tries: Vec<isize> = if hwnd != 0 { vec![hwnd, 0] } else { vec![0] };
    for h in tries {
        match grab(h, monitor).and_then(|(px, w, hh)| image::save(&out, &px, w, hh, None).map_err(|e| e.to_string())) {
            Ok(()) => {
                copy_files_to_clipboard(&[out.clone()]);
                return Ok(out);
            }
            Err(e) => last = e,
        }
    }
    Err(format!("Capture d'écran impossible : {last}"))
}

/// Met des fichiers dans le presse-papiers (CF_HDROP) : Ctrl+V dans Discord les envoie.
pub fn copy_files_to_clipboard(files: &[PathBuf]) -> bool {
    // DROPFILES (20 octets) + liste de chemins UTF-16 terminée par un double zéro
    let mut wide: Vec<u16> = Vec::new();
    for f in files {
        wide.extend(f.to_string_lossy().encode_utf16());
        wide.push(0);
    }
    wide.push(0);
    let header: [u32; 5] = [20, 0, 0, 0, 1]; // pFiles=20, pt=(0,0), fNC=0, fWide=1
    let size = 20 + wide.len() * 2;
    unsafe {
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, size) else { return false };
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(header.as_ptr() as *const u8, p, 20);
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, p.add(20), wide.len() * 2);
        let _ = GlobalUnlock(h);
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(15 /* CF_HDROP */, Some(HANDLE(h.0))).is_ok();
        let _ = CloseClipboard();
        let _: HGLOBAL = h;
        ok
    }
}
