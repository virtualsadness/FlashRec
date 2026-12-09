//! Touches globales (marchent même en jeu), sans les « voler » aux autres applis.
//!
//! On écoute le clavier de Windows (crochet bas niveau, comme le « appuyer pour parler » de Discord) :
//! la touche continue d'arriver normalement au jeu et aux autres programmes. Avant, RegisterHotKey
//! réservait la touche pour FlashRec seul (F10 ne marchait plus ailleurs).
//!
//! Les touches sont nommées d'après leur place sur un clavier QWERTY (codes « KeyboardEvent.code »
//! de l'interface) et reconnues par leur position physique : ça marche pareil en AZERTY.

use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MAPVK_VK_TO_VSC, MapVirtualKeyW, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// Comment reconnaître la touche : code virtuel (touches qui ne dépendent pas de la disposition)
/// ou code de position (lettres, chiffres, ponctuation, pavé numérique).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Match {
    Vk(u32),
    Scan(u32, bool),
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Combo {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    key: Match,
}

fn key_of(k: &str) -> Option<Match> {
    use Match::*;
    let up = k.to_uppercase();
    // F1 à F24
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(Vk(0x70 + n - 1));
    }
    // lettres : position QWERTY
    if up.len() == 1 {
        let c = up.as_bytes()[0];
        const ROW1: &[u8] = b"QWERTYUIOP";
        const ROW2: &[u8] = b"ASDFGHJKL";
        const ROW3: &[u8] = b"ZXCVBNM";
        if let Some(i) = ROW1.iter().position(|&x| x == c) {
            return Some(Scan(0x10 + i as u32, false));
        }
        if let Some(i) = ROW2.iter().position(|&x| x == c) {
            return Some(Scan(0x1E + i as u32, false));
        }
        if let Some(i) = ROW3.iter().position(|&x| x == c) {
            return Some(Scan(0x2C + i as u32, false));
        }
        // chiffres de la rangée du haut
        if c.is_ascii_digit() {
            return Some(Scan(if c == b'0' { 0x0B } else { 0x02 + (c - b'1') as u32 }, false));
        }
    }
    Some(match up.as_str() {
        // pavé numérique (position : marche aussi verrou numérique éteint)
        "NUM0" => Scan(0x52, false),
        "NUM1" => Scan(0x4F, false),
        "NUM2" => Scan(0x50, false),
        "NUM3" => Scan(0x51, false),
        "NUM4" => Scan(0x4B, false),
        "NUM5" => Scan(0x4C, false),
        "NUM6" => Scan(0x4D, false),
        "NUM7" => Scan(0x47, false),
        "NUM8" => Scan(0x48, false),
        "NUM9" => Scan(0x49, false),
        "NUMADD" => Scan(0x4E, false),
        "NUMSUB" => Scan(0x4A, false),
        "NUMMUL" => Scan(0x37, false),
        "NUMDIV" => Scan(0x35, true),
        "NUMDEC" => Scan(0x53, false),
        "NUMENTER" => Scan(0x1C, true),
        // ponctuation et symboles (position)
        "MINUS" => Scan(0x0C, false),
        "EQUAL" => Scan(0x0D, false),
        "BRACKETLEFT" => Scan(0x1A, false),
        "BRACKETRIGHT" => Scan(0x1B, false),
        "SEMICOLON" => Scan(0x27, false),
        "QUOTE" => Scan(0x28, false),
        "BACKQUOTE" => Scan(0x29, false),
        "BACKSLASH" => Scan(0x2B, false),
        "COMMA" => Scan(0x33, false),
        "PERIOD" => Scan(0x34, false),
        "SLASH" => Scan(0x35, false),
        "INTLBACKSLASH" => Scan(0x56, false),
        // touches de navigation et autres
        "INS" | "INSERT" => Vk(0x2D),
        "DEL" | "DELETE" => Vk(0x2E),
        "HOME" => Vk(0x24),
        "END" => Vk(0x23),
        "PGUP" | "PAGEUP" => Vk(0x21),
        "PGDOWN" | "PAGEDOWN" => Vk(0x22),
        "UP" => Vk(0x26),
        "DOWN" => Vk(0x28),
        "LEFT" => Vk(0x25),
        "RIGHT" => Vk(0x27),
        "PAUSE" => Vk(0x13),
        "SCROLLLOCK" => Vk(0x91),
        "NUMLOCK" => Vk(0x90),
        "CAPSLOCK" => Vk(0x14),
        "PRINT" | "PRINTSCREEN" => Vk(0x2C),
        "SPACE" => Vk(0x20),
        "TAB" => Vk(0x09),
        "ENTER" => Scan(0x1C, false),
        "BACKSPACE" => Vk(0x08),
        "MENU" | "CONTEXTMENU" => Vk(0x5D),
        _ => return None,
    })
}

fn parse(text: &str) -> Result<Combo, String> {
    let parts: Vec<&str> = text.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let Some(key) = parts.last() else { return Err("raccourci vide".into()) };
    let mut c = Combo { ctrl: false, alt: false, shift: false, win: false, key: Match::Vk(0) };
    for p in &parts[..parts.len() - 1] {
        match p.to_uppercase().as_str() {
            "CTRL" => c.ctrl = true,
            "ALT" => c.alt = true,
            "SHIFT" => c.shift = true,
            "WIN" | "META" => c.win = true,
            _ => return Err(format!("modificateur inconnu : {p}")),
        }
    }
    c.key = key_of(key).ok_or_else(|| format!("touche non gérée : {key}"))?;
    Ok(c)
}

/// Vérifie qu'un raccourci est compris (pour l'interface).
pub fn parse_hotkey(text: &str) -> Result<(), String> {
    parse(text).map(|_| ())
}

type Cb = Arc<dyn Fn(HotkeyEvent) + Send + Sync>;

pub enum HotkeyEvent {
    Pressed(usize),
    Failed(String),
}

struct State {
    combos: Vec<Option<Combo>>,
    suspended: bool,
    /// touche encore enfoncée (pour ignorer la répétition automatique)
    held: Option<Match>,
    tx: mpsc::Sender<usize>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn down(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wp.0 as u32;
        // les touches envoyées par un Stream Deck, une souris à macros ou AutoHotkey comptent aussi
        {
            if let Some(st) = STATE.get() {
                if let Ok(mut s) = st.try_lock() {
                    let ext = k.flags.0 & LLKHF_EXTENDED.0 != 0;
                    // certains logiciels de macros n'envoient que le code virtuel : on retrouve la position
                    let scan = if k.scanCode != 0 { k.scanCode } else { unsafe { MapVirtualKeyW(k.vkCode, MAPVK_VK_TO_VSC) } };
                    let hit = |m: &Match| match *m {
                        Match::Vk(v) => v == k.vkCode,
                        Match::Scan(sc, e) => sc == scan && e == ext,
                    };
                    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                        if !s.suspended && s.held.as_ref().is_none_or(|h| !hit(h)) {
                            let (ctrl, alt, shift) = (down(VK_CONTROL.0 as i32), down(VK_MENU.0 as i32), down(VK_SHIFT.0 as i32));
                            let win = down(VK_LWIN.0 as i32) || down(VK_RWIN.0 as i32);
                            let found = s.combos.iter().position(|c| {
                                c.is_some_and(|c| hit(&c.key) && c.ctrl == ctrl && c.alt == alt && c.shift == shift && c.win == win)
                            });
                            if let Some(i) = found {
                                s.held = Some(s.combos[i].unwrap().key);
                                let _ = s.tx.send(i);
                            }
                        }
                    } else if (msg == WM_KEYUP || msg == WM_SYSKEYUP) && s.held.as_ref().is_some_and(hit) {
                        s.held = None;
                    }
                }
            }
        }
    }
    // la touche continue toujours son chemin vers les autres applis
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wp, lp) }
}

pub struct Hotkeys {
    keys: Arc<Mutex<Vec<String>>>,
    cb: Cb,
    _tid: u32,
}

impl Hotkeys {
    /// keys[i] déclenche Pressed(i).
    pub fn start(keys: Vec<String>, cb: Cb) -> Self {
        let (tx, rx) = mpsc::channel::<usize>();
        let _ = STATE.set(Mutex::new(State { combos: Vec::new(), suspended: false, held: None, tx }));
        // le travail (sauvegarde, capture) se fait ici, jamais dans le crochet qui doit répondre tout de suite
        let cb2 = cb.clone();
        thread::spawn(move || {
            for i in rx {
                cb2(HotkeyEvent::Pressed(i));
            }
        });
        let (ttx, trx) = mpsc::channel();
        thread::spawn(move || unsafe {
            let _ = ttx.send(GetCurrentThreadId());
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_QUIT {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Ok(h) = h {
                let _ = UnhookWindowsHookEx(h);
            }
        });
        let me = Hotkeys { keys: Arc::new(Mutex::new(keys)), cb, _tid: trx.recv().unwrap_or(0) };
        me.reload();
        me
    }

    pub fn set(&self, i: usize, key: &str) {
        self.keys.lock().unwrap()[i] = key.to_string();
        self.reload();
    }

    pub fn reload(&self) {
        let keys = self.keys.lock().unwrap().clone();
        let combos = keys
            .iter()
            .map(|k| {
                if k.is_empty() {
                    return None;
                }
                parse(k).map_err(|e| (self.cb)(HotkeyEvent::Failed(format!("Raccourci {k} : {e}")))).ok()
            })
            .collect();
        if let Some(st) = STATE.get() {
            let mut s = st.lock().unwrap();
            s.combos = combos;
            s.suspended = false;
            s.held = None;
        }
    }

    /// Désactive toutes les touches (pendant qu'on en choisit une nouvelle).
    pub fn suspend(&self) {
        if let Some(st) = STATE.get() {
            st.lock().unwrap().suspended = true;
        }
    }

    #[allow(dead_code)]
    fn stop(&self) {
        unsafe {
            let _ = PostThreadMessageW(self._tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touches_comprises() {
        for k in ["F9", "F10", "Ctrl+F12", "Alt+Shift+A", "1", "0", "Num5", "NumAdd", "NumEnter", "Minus", "Comma", "Pause", "Up", "Ins", "Backquote"] {
            assert!(parse(k).is_ok(), "{k}");
        }
        assert_eq!(parse("A").unwrap().key, Match::Scan(0x1E, false));
        assert_eq!(parse("Q").unwrap().key, Match::Scan(0x10, false));
        assert_eq!(parse("1").unwrap().key, Match::Scan(0x02, false));
        assert_eq!(parse("F10").unwrap().key, Match::Vk(0x79));
        assert!(parse("Esc").is_err());
    }
}
