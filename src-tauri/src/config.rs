//! Réglages persistants : %APPDATA%\FlashRec\config.json (mêmes clés que FlashRec 1, donc repris tels quels).

use serde_json::{Map, Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

pub const APP_NAME: &str = "FlashRec";
pub const DURATIONS: [u32; 5] = [30, 60, 120, 180, 300];

fn defaults() -> Map<String, Value> {
    let v = json!({
        "hotkey": "F9",
        "screenshot_hotkey": "F10",
        "save_seconds": 60,
        "fps": 60,
        "quality": "high",
        "codec": "h264",
        "monitor": 0,
        "capture_mode": "screen",
        "capture_exe": "",
        "record_mic": true,
        "clips_dir": "",
        "discord_limit_mb": 10,
        "discord_priority": "sharp",
        "sharpen": false,
        "editor_loop": true,
        "theme": "rouge",
        "particles": true,
        "bg_image": "",
        "mode": "dark",
        "sidebar_mini": false,
        "lang": "fr",
        "bg_dim": 55,
        "bg_blur": 4,
        "open_editor_after_save": false,
        "sound_on_save": true,
        "autostart": false,
        "ffmpeg_path": ""
    });
    v.as_object().unwrap().clone()
}

pub fn appdata_dir() -> PathBuf {
    if let Ok(d) = std::env::var("FLASHREC_TEST_DIR") {
        return PathBuf::from(d).join("appdata");
    }
    PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into())).join(APP_NAME)
}

pub fn local_dir() -> PathBuf {
    if let Ok(d) = std::env::var("FLASHREC_TEST_DIR") {
        return PathBuf::from(d).join("local");
    }
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into())).join(APP_NAME)
}

fn config_file() -> PathBuf {
    appdata_dir().join("config.json")
}

pub struct Config {
    data: Mutex<Map<String, Value>>,
}

impl Config {
    pub fn load() -> Self {
        let mut data = defaults();
        if let Ok(txt) = fs::read_to_string(config_file()) {
            if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(txt.trim_start_matches('\u{feff}')) {
                for (k, v) in saved {
                    if data.contains_key(&k) {
                        data.insert(k, v);
                    }
                }
            }
        }
        Config { data: Mutex::new(data) }
    }

    pub fn all(&self) -> Map<String, Value> {
        self.data.lock().unwrap().clone()
    }

    pub fn get(&self, key: &str) -> Value {
        self.data.lock().unwrap().get(key).cloned().unwrap_or(Value::Null)
    }

    pub fn get_str(&self, key: &str) -> String {
        self.get(key).as_str().unwrap_or_default().to_string()
    }

    pub fn get_u64(&self, key: &str) -> u64 {
        self.get(key).as_u64().unwrap_or(0)
    }

    pub fn get_bool(&self, key: &str) -> bool {
        self.get(key).as_bool().unwrap_or(false)
    }

    /// Change une valeur connue et enregistre. Renvoie false si la clé n'existe pas.
    pub fn set(&self, key: &str, value: Value) -> bool {
        let mut d = self.data.lock().unwrap();
        if !d.contains_key(key) {
            return false;
        }
        d.insert(key.to_string(), value);
        let _ = fs::create_dir_all(appdata_dir());
        let _ = fs::write(config_file(), serde_json::to_string_pretty(&*d).unwrap_or_default());
        true
    }

    pub fn clips_dir(&self) -> PathBuf {
        let s = self.get_str("clips_dir");
        let p = if s.is_empty() {
            PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("Videos").join(APP_NAME)
        } else {
            PathBuf::from(s)
        };
        let _ = fs::create_dir_all(&p);
        p
    }
}
