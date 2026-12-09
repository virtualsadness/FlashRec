//! Touches globales (marchent même en jeu) : RegisterHotKey dans un fil dédié.

use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PostThreadMessageW, WM_APP, WM_HOTKEY};

pub fn parse_hotkey(text: &str) -> Result<(HOT_KEY_MODIFIERS, u32), String> {
    let parts: Vec<String> = text.split('+').map(|p| p.trim().to_uppercase()).filter(|p| !p.is_empty()).collect();
    let Some(key) = parts.last() else { return Err("raccourci vide".into()) };
    let mut mods = HOT_KEY_MODIFIERS(0);
    for p in &parts[..parts.len() - 1] {
        mods |= match p.as_str() {
            "CTRL" => MOD_CONTROL,
            "ALT" => MOD_ALT,
            "SHIFT" => MOD_SHIFT,
            "WIN" | "META" => MOD_WIN,
            _ => return Err(format!("modificateur inconnu : {p}")),
        };
    }
    let k = key.as_str();
    let vk = if k.len() > 1 && k.starts_with('F') && k[1..].parse::<u32>().map(|n| (1..=24).contains(&n)).unwrap_or(false) {
        0x70 + k[1..].parse::<u32>().unwrap() - 1
    } else if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) {
        k.chars().next().unwrap() as u32
    } else if let Some(n) = k.strip_prefix("NUM").and_then(|n| n.parse::<u32>().ok()) {
        0x60 + n
    } else {
        match k {
            "INS" | "INSERT" => 0x2D,
            "DEL" | "DELETE" => 0x2E,
            "HOME" => 0x24,
            "END" => 0x23,
            "PGUP" | "PAGEUP" => 0x21,
            "PGDOWN" | "PAGEDOWN" => 0x22,
            "PAUSE" => 0x13,
            "SCROLLLOCK" => 0x91,
            "PRINT" | "PRINTSCREEN" => 0x2C,
            "SPACE" => 0x20,
            _ => return Err(format!("touche non gérée : {k}")),
        }
    };
    Ok((mods, vk))
}

type Cb = Arc<dyn Fn(HotkeyEvent) + Send + Sync>;

pub enum HotkeyEvent {
    Pressed(usize),
    Failed(usize, String),
}

pub struct Hotkeys {
    keys: Arc<Mutex<Vec<String>>>,
    tid: u32,
}

impl Hotkeys {
    /// keys[i] déclenche Pressed(i).
    pub fn start(keys: Vec<String>, cb: Cb) -> Self {
        let keys = Arc::new(Mutex::new(keys));
        let k2 = keys.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || unsafe {
            let _ = tx.send(GetCurrentThreadId());
            let register = |keys: &Vec<String>| {
                for (i, k) in keys.iter().enumerate() {
                    let _ = UnregisterHotKey(None, i as i32 + 1);
                    if k.is_empty() {
                        continue;
                    }
                    match parse_hotkey(k) {
                        Ok((m, vk)) => {
                            if RegisterHotKey(None, i as i32 + 1, m | MOD_NOREPEAT, vk).is_err() {
                                cb(HotkeyEvent::Failed(i, format!("La touche {k} est déjà utilisée par une autre application.")));
                            }
                        }
                        Err(e) => cb(HotkeyEvent::Failed(i, e)),
                    }
                }
            };
            register(&k2.lock().unwrap());
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY {
                    cb(HotkeyEvent::Pressed(msg.wParam.0 - 1));
                } else if msg.message == WM_APP + 1 {
                    let ks = k2.lock().unwrap().clone();
                    register(&ks);
                } else if msg.message == WM_APP + 2 {
                    for i in 0..k2.lock().unwrap().len() {
                        let _ = UnregisterHotKey(None, i as i32 + 1);
                    }
                }
            }
        });
        let tid = rx.recv().unwrap_or(0);
        Hotkeys { keys, tid }
    }

    pub fn set(&self, i: usize, key: &str) {
        self.keys.lock().unwrap()[i] = key.to_string();
        self.reload();
    }

    pub fn reload(&self) {
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_APP + 1, WPARAM(0), LPARAM(0));
        }
    }

    /// Désactive toutes les touches (pendant qu'on en choisit une nouvelle).
    pub fn suspend(&self) {
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_APP + 2, WPARAM(0), LPARAM(0));
        }
    }
}
