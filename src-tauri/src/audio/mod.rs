//! Capture audio continue : une piste par application + le micro.

pub mod ring;
pub mod wasapi;

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ring::Ring;
use wasapi::Capture;

use crate::recorder::now;
use crate::wincapture::friendly_name;

const IGNORED: &[&str] = &["ffmpeg.exe", "audiodg.exe", "flashrec.exe"];

pub struct Source {
    pub pid: u32,
    pub name: String,
    pub ring: Arc<Ring>,
    pub ended_at: Option<f64>,
}

/// Une capture par appli qui fait du son. Un seul fil pour toutes.
pub struct AppAudio {
    pub sources: Arc<Mutex<Vec<Source>>>,
    stop: Arc<AtomicBool>,
    seconds: Arc<Mutex<f64>>,
    pub supported: Arc<AtomicBool>,
}

impl AppAudio {
    pub fn start(seconds: f64) -> Self {
        let me = AppAudio {
            sources: Arc::new(Mutex::new(Vec::new())),
            stop: Arc::new(AtomicBool::new(false)),
            seconds: Arc::new(Mutex::new(seconds)),
            supported: Arc::new(AtomicBool::new(true)),
        };
        let (sources, stop, secs, supported) = (me.sources.clone(), me.stop.clone(), me.seconds.clone(), me.supported.clone());
        thread::Builder::new()
            .name("audio-apps".into())
            .spawn(move || {
                wasapi::co_init();
                let my_pid = std::process::id();
                let mut caps: HashMap<u32, Capture> = HashMap::new();
                let mut failed: HashSet<u32> = HashSet::new();
                let mut buf: Vec<i16> = Vec::new();
                let mut last_scan = 0.0;
                while !stop.load(Ordering::Relaxed) {
                    let t = now();
                    if t - last_scan > 0.7 {
                        last_scan = t;
                        if let Ok(apps) = wasapi::list_audio_apps() {
                            for (pid, exe) in apps {
                                if pid == my_pid || caps.contains_key(&pid) || failed.contains(&pid)
                                    || IGNORED.contains(&exe.to_lowercase().as_str())
                                    || sources.lock().unwrap().iter().any(|s| s.pid == pid && s.ended_at.is_none())
                                {
                                    continue;
                                }
                                match Capture::process(pid) {
                                    Ok(c) => {
                                        caps.insert(pid, c);
                                        let ring = Arc::new(Ring::new(*secs.lock().unwrap()));
                                        let mut src = sources.lock().unwrap();
                                        src.retain(|s| s.pid != pid);
                                        src.push(Source { pid, name: friendly_name(&exe), ring, ended_at: None });
                                    }
                                    Err(e) => {
                                        failed.insert(pid);
                                        // E_NOTIMPL / classe absente : Windows trop ancien pour le son par appli
                                        if matches!(e.code().0 as u32, 0x8000_4001 | 0x8004_0154) {
                                            supported.store(false, Ordering::Relaxed);
                                        }
                                    }
                                }
                            }
                        }
                        let keep = *secs.lock().unwrap() + 30.0;
                        sources.lock().unwrap().retain(|s| s.ended_at.map(|e| t - e < keep).unwrap_or(true));
                    }
                    let list: Vec<(u32, Arc<Ring>)> =
                        sources.lock().unwrap().iter().filter(|s| s.ended_at.is_none()).map(|s| (s.pid, s.ring.clone())).collect();
                    for (pid, ring) in list {
                        let Some(c) = caps.get(&pid) else { continue };
                        match c.read(&mut buf) {
                            Ok(()) => {
                                let t = now();
                                if !buf.is_empty() {
                                    ring.push(&buf, t);
                                } else if t - ring.last_push() > 0.1 {
                                    ring.pad_to(t);
                                    ring.decay();
                                }
                            }
                            Err(_) => {
                                caps.remove(&pid);
                                if let Some(s) = sources.lock().unwrap().iter_mut().find(|s| s.pid == pid) {
                                    s.ended_at = Some(now());
                                }
                                if !wasapi::process_alive(pid) {
                                    failed.remove(&pid);
                                }
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            })
            .ok();
        me
    }

    pub fn set_seconds(&self, s: f64) {
        *self.seconds.lock().unwrap() = s;
        for src in self.sources.lock().unwrap().iter() {
            src.ring.set_seconds(s);
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Pistes par appli (regroupées par nom) entre t0 et t1, sans les applis restées muettes.
    pub fn collect(&self, t0: f64, t1: f64) -> Vec<(String, Vec<i16>)> {
        let srcs: Vec<(String, Arc<Ring>)> = self.sources.lock().unwrap().iter().map(|s| (s.name.clone(), s.ring.clone())).collect();
        let mut groups: Vec<(String, Vec<i16>)> = Vec::new();
        for (name, ring) in srcs {
            let a = ring.get(t0, t1);
            if a.is_empty() || a.iter().all(|v| v.unsigned_abs() < 40) {
                continue;
            }
            if let Some(g) = groups.iter_mut().find(|g| g.0 == name) {
                for (x, y) in g.1.iter_mut().zip(a.iter()) {
                    *x = (*x as i32 + *y as i32).clamp(-32768, 32767) as i16;
                }
            } else {
                groups.push((name, a));
            }
        }
        let order = |n: &str| match n {
            "FiveM" | "GTA V" => 0,
            "Discord" => 1,
            _ => 5,
        };
        groups.sort_by(|a, b| (order(&a.0), a.0.clone()).cmp(&(order(&b.0), b.0.clone())));
        groups
    }

    /// Applis qui font du son en ce moment (pour l'affichage).
    pub fn active_names(&self) -> Vec<String> {
        let t = now();
        let mut v: Vec<String> = self
            .sources
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.ended_at.is_none() && s.ring.level() > 0.003 && t - s.ring.last_push() < 2.0)
            .map(|s| s.name.clone())
            .collect();
        v.sort();
        v.dedup();
        v
    }
}

impl Drop for AppAudio {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Micro par défaut (suit les changements de périphérique), ou tout le son du PC (secours).
pub struct DeviceAudio {
    pub ring: Arc<Ring>,
    stop: Arc<AtomicBool>,
}

impl DeviceAudio {
    pub fn start(seconds: f64, mic: bool) -> Self {
        let ring = Arc::new(Ring::new(seconds));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s) = (ring.clone(), stop.clone());
        thread::Builder::new()
            .name(if mic { "audio-mic" } else { "audio-pc" }.into())
            .spawn(move || {
                wasapi::co_init();
                let mut buf = Vec::new();
                while !s.load(Ordering::Relaxed) {
                    match Capture::default_device(mic) {
                        Ok((cap, id)) => {
                            let mut last_check = now();
                            while !s.load(Ordering::Relaxed) {
                                if cap.read(&mut buf).is_err() {
                                    break;
                                }
                                let t = now();
                                if !buf.is_empty() {
                                    r.push(&buf, t);
                                } else if t - r.last_push() > 0.1 {
                                    r.pad_to(t);
                                }
                                if t - last_check > 3.0 {
                                    last_check = t;
                                    if Capture::default_id(mic) != id {
                                        break; // nouveau périphérique par défaut
                                    }
                                }
                                thread::sleep(Duration::from_millis(15));
                            }
                        }
                        Err(_) => {
                            r.pad_to(now());
                            thread::sleep(Duration::from_secs(2));
                        }
                    }
                }
            })
            .ok();
        DeviceAudio { ring, stop }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for DeviceAudio {
    fn drop(&mut self) {
        self.stop();
    }
}
