//! Petites choses du système : écrans, démarrage avec Windows.

use serde::Serialize;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::core::BOOL;

#[derive(Serialize)]
pub struct Screen {
    pub index: usize,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

unsafe extern "system" fn mon_cb(h: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
    unsafe {
        let v = &mut *(l.0 as *mut Vec<Screen>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(h, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            v.push(Screen { index: v.len(), width: r.right - r.left, height: r.bottom - r.top, primary: mi.dwFlags & 1 != 0 });
        }
        true.into()
    }
}

pub fn screens() -> Vec<Screen> {
    let mut v: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(mon_cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

pub fn set_autostart(on: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new("reg");
    c.creation_flags(0x0800_0000); // sans fenêtre de console
    if on {
        c.args(["add", RUN_KEY, "/v", "FlashRec", "/t", "REG_SZ", "/f", "/d", &format!("\"{}\" --background", exe.display())]);
    } else {
        c.args(["delete", RUN_KEY, "/v", "FlashRec", "/f"]);
    }
    let st = c.status().map_err(|e| e.to_string())?;
    if st.success() || !on { Ok(()) } else { Err("Impossible de modifier le démarrage automatique.".into()) }
}
