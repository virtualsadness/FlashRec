//! Capture d'écran PNG de ce qui est filmé (écran ou fenêtre de l'appli), copiée dans le presse-papiers.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

use crate::ffmpeg;

static BUSY: Mutex<()> = Mutex::new(());

fn args(hwnd: isize, monitor: u64, out: &Path) -> Vec<String> {
    let grab = if hwnd != 0 {
        format!("gfxcapture=hwnd={hwnd}:max_framerate=30:capture_cursor=0")
    } else {
        format!("ddagrab=output_idx={monitor}:framerate=30:draw_mouse=0")
    };
    // 3e image : la toute première peut être vide le temps que la capture démarre
    [
        "-hide_banner", "-loglevel", "error", "-y", "-filter_complex", &format!("{grab},hwdownload,format=bgra[v]"),
        "-map", "[v]", "-frames:v", "3", "-update", "1", "-compression_level", "3", &out.to_string_lossy(),
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

pub fn take(ff: &PathBuf, folder: &Path, hwnd: isize, monitor: u64) -> Result<PathBuf, String> {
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
        let mut child = ffmpeg::command(ff)
            .args(args(h, monitor, &out))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        ffmpeg::tie_to_app(&child);
        let t = std::time::Instant::now();
        let ok = loop {
            if let Ok(Some(s)) = child.try_wait() {
                break s.success();
            }
            if t.elapsed() > Duration::from_secs(8) {
                let _ = child.kill();
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if ok && out.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            copy_files_to_clipboard(&[out.clone()]);
            return Ok(out);
        }
        if let Ok(o) = child.wait_with_output() {
            last = String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or_default().to_string();
        }
    }
    Err(format!("Capture d'écran impossible{}", if last.is_empty() { ".".into() } else { format!(" : {last}") }))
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
