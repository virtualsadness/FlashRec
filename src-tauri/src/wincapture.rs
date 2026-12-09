//! Fenêtres des applications ouvertes (pour filmer une seule appli : FiveM, Discord, Roblox…).

use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

#[derive(Serialize, Clone, Debug)]
pub struct AppWindow {
    pub hwnd: isize,
    pub exe: String,
    pub area: i64,
}

const SKIP: &[&str] = &[
    "explorer.exe", "textinputhost.exe", "applicationframehost.exe", "systemsettings.exe", "shellexperiencehost.exe",
    "searchhost.exe", "startmenuexperiencehost.exe", "lockapp.exe", "flashrec.exe", "msedgewebview2.exe",
];

/// Nom d'exe sans numéro de build : FiveM_b3889_GTAProcess.exe -> fivem_gtaprocess.exe
pub fn canon(exe: &str) -> String {
    let re = regex::Regex::new(r"_b\d+_").unwrap();
    re.replace_all(&exe.to_lowercase(), "_").into_owned()
}

pub fn exe_of(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit('\\').next().map(|s| s.to_string())
    }
}

unsafe extern "system" fn enum_cb(h: HWND, l: LPARAM) -> BOOL {
    unsafe {
        let out = &mut *(l.0 as *mut Vec<AppWindow>);
        if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 {
            return true.into();
        }
        if let Ok(owner) = GetWindow(h, GW_OWNER) {
            if !owner.is_invalid() {
                return true.into();
            }
        }
        if (GetWindowLongW(h, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0 != 0 {
            return true.into();
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        if cloaked != 0 {
            return true.into();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == std::process::id() {
            return true.into();
        }
        if let Some(exe) = exe_of(pid) {
            if SKIP.contains(&exe.to_lowercase().as_str()) {
                return true.into();
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            let area = if IsIconic(h).as_bool() { 1 } else { ((r.right - r.left) as i64) * ((r.bottom - r.top) as i64) };
            out.push(AppWindow { hwnd: h.0 as isize, exe, area });
        }
        true.into()
    }
}

pub fn list_app_windows() -> Vec<AppWindow> {
    let mut v: Vec<AppWindow> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// La plus grande fenêtre de chaque appli.
pub fn list_apps() -> Vec<AppWindow> {
    let mut best: Vec<AppWindow> = Vec::new();
    for w in list_app_windows() {
        match best.iter_mut().find(|b| canon(&b.exe) == canon(&w.exe)) {
            Some(b) if b.area < w.area => *b = w,
            Some(_) => {}
            None => best.push(w),
        }
    }
    best.sort_by(|a, b| a.exe.to_lowercase().cmp(&b.exe.to_lowercase()));
    best
}

pub fn find_window(exe: &str) -> isize {
    let want = canon(exe);
    list_app_windows()
        .into_iter()
        .filter(|w| canon(&w.exe) == want)
        .max_by_key(|w| w.area)
        .map(|w| w.hwnd)
        .unwrap_or(0)
}

pub fn window_alive(hwnd: isize) -> bool {
    unsafe { IsWindow(Some(HWND(hwnd as *mut _))).as_bool() && IsWindowVisible(HWND(hwnd as *mut _)).as_bool() }
}

pub fn friendly_name(exe: &str) -> String {
    let c = canon(exe);
    let base = c.trim_end_matches(".exe");
    match base {
        "fivem_gtaprocess" | "fivem" => "FiveM".into(),
        "robloxplayerbeta" => "Roblox".into(),
        "discord" => "Discord".into(),
        "claude" => "Claude".into(),
        "chrome" => "Chrome".into(),
        "msedge" => "Edge".into(),
        "firefox" => "Firefox".into(),
        _ => {
            let raw = exe.trim_end_matches(".exe").trim_end_matches(".EXE");
            let mut s = raw.to_string();
            if let Some(f) = s.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            s
        }
    }
}
