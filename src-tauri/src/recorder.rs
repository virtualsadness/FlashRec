//! Enregistreur « replay » 100 % Windows : capture de l'écran par Windows, encodage H.264 par la carte
//! graphique, les dernières secondes gardées en mémoire. Sur la touche, MP4 écrit directement (sans perte).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::audio::ring::{CH, RATE};
use crate::audio::{AppAudio, DeviceAudio};
use crate::config::{Config, local_dir};
use crate::native::capture::{Capture, Gpu};
use crate::native::venc::{Packet, VideoEnc};
use crate::native::{aenc, image, mp4};
use crate::wincapture::{find_window, friendly_name, window_alive};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

pub fn temp_dir() -> PathBuf {
    local_dir().join("temp2")
}
pub fn thumbs_dir() -> PathBuf {
    local_dir().join("thumbs")
}

#[derive(Serialize, Clone)]
pub struct Status {
    pub state: String, // rec, paused, starting, error
    pub msg: String,
    pub desc: String,  // ce qui est filmé
    pub encoder: String,
}

struct St {
    running: bool,
    generation: u64,
    status: Status,
    cur_hwnd: isize,
    enc_idx: usize,
    app_fail_until: f64,
}

type Thumb = (Vec<u8>, u32, u32);

pub struct Recorder {
    app: AppHandle,
    cfg: Arc<Config>,
    st: Mutex<St>,
    save_lock: Mutex<()>,
    /// une seule capture vidéo à la fois : la suivante attend que la précédente ait tout rendu
    vslot: Mutex<()>,
    apps: Mutex<Option<AppAudio>>,
    mic: Mutex<Option<DeviceAudio>>,
    master: Mutex<Option<DeviceAudio>>,
    /// images encodées des dernières secondes
    video: Mutex<VecDeque<Packet>>,
    /// (largeur, hauteur, i/s) de la vidéo en cours
    vinfo: Mutex<Option<(u32, u32, u32)>>,
    /// SPS / PPS H.264 (en-têtes de la vidéo)
    params: Mutex<(Vec<u8>, Vec<u8>)>,
    thumb_req: Mutex<Option<mpsc::Sender<Thumb>>>,
}

/// Journal des problèmes d'enregistrement : %LOCALAPPDATA%\FlashRec\flashrec.log (gardé petit).
pub fn log_event(msg: &str) {
    use std::io::Write as _;
    let p = local_dir().join("flashrec.log");
    if std::fs::metadata(&p).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&p, local_dir().join("flashrec.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

pub fn quality_q(q: &str) -> u32 {
    match q {
        "balanced" => 23,
        "ultra" => 15,
        _ => 19,
    }
}

fn com_init() {
    crate::audio::wasapi::co_init();
    crate::native::venc::mf_start();
}

impl Recorder {
    pub fn new(app: AppHandle, cfg: Arc<Config>) -> Arc<Self> {
        for d in [temp_dir(), thumbs_dir()] {
            let _ = std::fs::create_dir_all(d);
        }
        // ancien tampon sur disque (versions avec FFmpeg)
        let _ = std::fs::remove_dir_all(local_dir().join("buffer2"));
        Arc::new(Recorder {
            app,
            cfg,
            st: Mutex::new(St {
                running: false,
                generation: 0,
                status: Status { state: "paused".into(), msg: "En pause".into(), desc: String::new(), encoder: String::new() },
                cur_hwnd: 0,
                enc_idx: 0,
                app_fail_until: 0.0,
            }),
            save_lock: Mutex::new(()),
            vslot: Mutex::new(()),
            apps: Mutex::new(None),
            mic: Mutex::new(None),
            master: Mutex::new(None),
            video: Mutex::new(VecDeque::new()),
            vinfo: Mutex::new(None),
            params: Mutex::new((Vec::new(), Vec::new())),
            thumb_req: Mutex::new(None),
        })
    }

    pub fn app(&self) -> &AppHandle {
        &self.app
    }

    pub fn current_hwnd(&self) -> isize {
        let st = self.st.lock().unwrap();
        if st.running { st.cur_hwnd } else { 0 }
    }

    pub fn status(&self) -> Status {
        self.st.lock().unwrap().status.clone()
    }

    pub fn is_running(&self) -> bool {
        self.st.lock().unwrap().running
    }

    fn set_status(&self, state: &str, msg: &str) {
        let s = {
            let mut st = self.st.lock().unwrap();
            st.status.state = state.into();
            st.status.msg = msg.into();
            st.status.clone()
        };
        let _ = self.app.emit("rec-status", s);
    }

    fn alive(&self, generation: u64) -> bool {
        let st = self.st.lock().unwrap();
        st.running && st.generation == generation
    }

    // ------------------------------------------------------------------ cycle
    pub fn start(self: &Arc<Self>) {
        let generation = {
            let mut st = self.st.lock().unwrap();
            st.running = true;
            st.generation += 1;
            st.generation
        };
        self.set_status("starting", "Démarrage de l'enregistrement…");
        {
            let mut apps = self.apps.lock().unwrap();
            if apps.is_none() {
                *apps = Some(AppAudio::start(self.audio_seconds()));
            }
        }
        self.apply_mic();
        let me = self.clone();
        thread::Builder::new().name("video".into()).spawn(move || me.run_video(generation)).ok();
    }

    pub fn stop(&self) {
        {
            let mut st = self.st.lock().unwrap();
            st.running = false;
            st.generation += 1;
        }
        *self.apps.lock().unwrap() = None;
        *self.mic.lock().unwrap() = None;
        *self.master.lock().unwrap() = None;
        self.video.lock().unwrap().clear();
        self.set_status("paused", "En pause");
    }

    /// Ce qu'on garde en mémoire : la durée choisie + une marge.
    fn audio_seconds(&self) -> f64 {
        self.cfg.get_u64("save_seconds") as f64 + 25.0
    }
    fn video_seconds(&self) -> f64 {
        self.cfg.get_u64("save_seconds") as f64 + 6.0
    }

    pub fn set_audio_seconds(&self) {
        let s = self.audio_seconds();
        if let Some(a) = self.apps.lock().unwrap().as_ref() {
            a.set_seconds(s);
        }
        for d in [&self.mic, &self.master] {
            if let Some(d) = d.lock().unwrap().as_ref() {
                d.ring.set_seconds(s);
            }
        }
    }

    pub fn apply_mic(&self) {
        let want = self.cfg.get_bool("record_mic") && self.st.lock().unwrap().running;
        let mut mic = self.mic.lock().unwrap();
        if want && mic.is_none() {
            *mic = Some(DeviceAudio::start(self.audio_seconds(), true));
        } else if !want {
            *mic = None;
        }
    }

    /// Applis qui font du son en ce moment.
    pub fn active_sources(&self) -> Vec<String> {
        self.apps.lock().unwrap().as_ref().map(|a| a.active_names()).unwrap_or_default()
    }

    fn pick_source(&self) {
        let mode = self.cfg.get_str("capture_mode");
        let exe = self.cfg.get_str("capture_exe");
        if mode == "app" && !exe.is_empty() {
            let name = friendly_name(&exe);
            if now() < self.st.lock().unwrap().app_fail_until {
                let mut st = self.st.lock().unwrap();
                st.cur_hwnd = 0;
                st.status.desc = format!("Écran entier ({name} ne se laisse pas filmer, nouvel essai bientôt)");
                return;
            }
            // chercher la fenêtre SANS garder le verrou : lire le titre d'une fenêtre peut attendre la fenêtre
            // de FlashRec elle-même, qui attendrait ce verrou (l'appli se figeait)
            let hwnd = find_window(&exe);
            let mut st = self.st.lock().unwrap();
            st.cur_hwnd = hwnd;
            st.status.desc = if hwnd != 0 { name } else { format!("Écran entier, en attendant {name}") };
        } else {
            let mut st = self.st.lock().unwrap();
            st.cur_hwnd = 0;
            st.status.desc = format!("Écran {}", self.cfg.get_u64("monitor") + 1);
        }
    }

    fn run_video(self: Arc<Self>, generation: u64) {
        // changer de cible relançait la capture pendant que l'ancienne tournait encore : plusieurs captures
        // et encodeurs en même temps sur la carte graphique, et FlashRec se fermait. On attend notre tour.
        let _slot = self.vslot.lock().unwrap_or_else(|e| e.into_inner());
        if !self.alive(generation) {
            return; // une relance plus récente a déjà pris la suite
        }
        com_init();
        let mut fails = 0u32;
        while self.alive(generation) {
            self.pick_source();
            let hwnd = self.st.lock().unwrap().cur_hwnd;
            let started = Instant::now();
            let r = self.session(generation, hwnd);
            *self.vinfo.lock().unwrap() = None;
            if !self.alive(generation) {
                return;
            }
            match r {
                Ok(()) => fails = 0, // on change de source (fenêtre apparue / fermée)
                Err(e) => {
                    if hwnd != 0 && started.elapsed() < Duration::from_secs(8) {
                        self.st.lock().unwrap().app_fail_until = now() + 30.0;
                    }
                    if started.elapsed() > Duration::from_secs(30) {
                        fails = 0;
                    }
                    fails += 1;
                    log_event(&format!("capture arrêtée (essai {fails}) : {e}"));
                    self.set_status("error", &format!("Capture interrompue, relance… {}", e.chars().take(120).collect::<String>()));
                    thread::sleep(Duration::from_secs(fails.min(5) as u64));
                }
            }
        }
    }

    /// Une séance de capture sur une source. Ok = il faut changer de source.
    fn session(&self, generation: u64, hwnd: isize) -> Result<(), String> {
        let gpu = Gpu::new().map_err(|e| format!("carte graphique : {e}"))?;
        let mut cap = Capture::new(&gpu, hwnd, self.cfg.get_u64("monitor") as usize, true).map_err(|e| format!("capture : {e}"))?;
        if !cap.first(3000).map_err(|e| e.to_string())? {
            return Err("Windows n'envoie aucune image".into());
        }
        let fps = (self.cfg.get_u64("fps") as u32).clamp(10, 144);
        let skip = self.st.lock().unwrap().enc_idx;
        let mut enc = VideoEnc::new(&gpu, cap.w, cap.h, fps, &self.cfg.get_str("quality"), skip).map_err(|e| format!("encodeur : {e}"))?;
        {
            let mut st = self.st.lock().unwrap();
            st.status.encoder = if enc.hw { enc.name.clone() } else { format!("{} (logiciel)", enc.name) };
        }
        log_event(&format!("enregistrement : {} · {}x{} {} i/s", enc.name, enc.w, enc.h, enc.fps));
        self.video.lock().unwrap().clear();
        *self.vinfo.lock().unwrap() = Some((enc.w, enc.h, enc.fps));
        let period = 1.0 / enc.fps as f64;
        let started = Instant::now();
        let mut got = false;
        let mut next = now();
        // images posées sur une grille régulière (1/i/s) : vidéo fluide, horodatage toujours croissant
        let t0 = next;
        let mut last_slot = -1i64;
        let mut out: Vec<Packet> = Vec::new();
        let mut last_check = Instant::now();
        loop {
            if !self.alive(generation) {
                return Ok(());
            }
            let n = now();
            if next > n {
                thread::sleep(Duration::from_secs_f64(next - n));
            }
            let t = now();
            next += period;
            if next < t - period {
                next = t + period; // trop de retard : on repart de maintenant
            }
            cap.grab().map_err(|e| format!("capture : {e}"))?;
            let tex = cap.tex.clone().unwrap();
            let slot = (((t - t0) * enc.fps as f64).round() as i64).max(last_slot + 1);
            last_slot = slot;
            let tq = t0 + slot as f64 / enc.fps as f64;
            if let Err(e) = enc.encode(&tex, cap.w, cap.h, tq, &mut out) {
                if !got {
                    self.st.lock().unwrap().enc_idx += 1; // cet encodeur ne marche pas : le suivant
                }
                return Err(format!("encodeur {} : {e}", enc.name));
            }
            if !out.is_empty() {
                if !got {
                    got = true;
                    self.set_status("rec", "Enregistrement en continu");
                }
                self.push(&mut out);
            } else if !got && started.elapsed() > Duration::from_secs(4) {
                self.st.lock().unwrap().enc_idx += 1;
                return Err(format!("l'encodeur {} ne répond pas", enc.name));
            }
            if let Some(tx) = self.thumb_req.lock().unwrap().take() {
                if let Ok(px) = gpu.read_bgra(&tex) {
                    let _ = tx.send(px);
                }
            }
            // mode « une appli » : on bascule quand la fenêtre apparaît ou disparaît
            if last_check.elapsed() >= Duration::from_millis(2500) {
                last_check = Instant::now();
                let exe = self.cfg.get_str("capture_exe");
                let app_mode = self.cfg.get_str("capture_mode") == "app" && !exe.is_empty();
                let fail_until = self.st.lock().unwrap().app_fail_until;
                let need = if !app_mode {
                    hwnd != 0
                } else if hwnd != 0 {
                    !window_alive(hwnd)
                } else {
                    now() >= fail_until && find_window(&exe) != 0
                };
                if need {
                    return Ok(());
                }
            }
        }
    }

    fn push(&self, out: &mut Vec<Packet>) {
        let keep = self.video_seconds();
        let mut v = self.video.lock().unwrap();
        for p in out.drain(..) {
            if p.key {
                let (mut sps, mut pps) = (None, None);
                for n in mp4::nals(&p.data) {
                    match n[0] & 0x1f {
                        7 => sps = Some(n.to_vec()),
                        8 => pps = Some(n.to_vec()),
                        _ => {}
                    }
                }
                if let (Some(s), Some(q)) = (sps, pps) {
                    *self.params.lock().unwrap() = (s, q);
                }
            }
            v.push_back(p);
        }
        let newest = v.back().map(|p| p.t).unwrap_or(0.0);
        while v.front().map(|p| p.t < newest - keep).unwrap_or(false) {
            v.pop_front();
        }
    }

    pub fn buffered_seconds(&self) -> f64 {
        let v = self.video.lock().unwrap();
        match (v.front(), v.back()) {
            (Some(a), Some(b)) => b.t - a.t,
            _ => 0.0,
        }
    }

    // ------------------------------------------------------------------ sauvegarde
    pub fn save_clip(self: &Arc<Self>, seconds: f64) {
        let me = self.clone();
        thread::spawn(move || {
            let Ok(_g) = me.save_lock.try_lock() else {
                return; // une sauvegarde est déjà en cours
            };
            com_init();
            let _ = me.app.emit("clip-saving", ());
            match me.do_save(seconds) {
                Ok((path, dur)) => {
                    let _ = me.app.emit("clip-saved", serde_json::json!({ "path": path, "duration": dur }));
                }
                Err(e) => {
                    log_event(&format!("sauvegarde impossible : {e}"));
                    let _ = me.app.emit("clip-failed", e);
                }
            }
        });
    }

    fn do_save(&self, seconds: f64) -> Result<(String, f64), String> {
        if self.st.lock().unwrap().status.state != "rec" {
            return Err("L'enregistrement n'est pas actif.".into());
        }
        let (w, h, fps) = self.vinfo.lock().unwrap().ok_or("L'enregistrement n'est pas actif.")?;
        // vignette : l'image affichée en ce moment
        let (tx, rx) = mpsc::channel::<Thumb>();
        *self.thumb_req.lock().unwrap() = Some(tx);
        thread::sleep(Duration::from_millis(120)); // les toutes dernières images sortent de l'encodeur
        let packets: Vec<(f64, Vec<u8>, bool)> = {
            let v = self.video.lock().unwrap();
            let Some(last) = v.back() else { return Err("Tampon vide : attends quelques secondes après le démarrage.".into()) };
            let from = last.t - seconds;
            // on part de l'image clé juste avant le début voulu
            let start = v.iter().rposition(|p| p.key && p.t <= from).or_else(|| v.iter().position(|p| p.key));
            let Some(start) = start else { return Err("Tampon vide : attends quelques secondes après le démarrage.".into()) };
            v.iter().skip(start).map(|p| (p.t, p.data.clone(), p.key)).collect()
        };
        let v0 = packets[0].0;
        let v1 = packets.last().unwrap().0 + 1.0 / fps as f64;
        let dur = v1 - v0;

        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let clips = self.cfg.clips_dir();
        let _ = std::fs::create_dir_all(&clips);
        let out = clips.join(format!("Clip_{stamp}.mp4"));

        // une piste par appli entendue, puis le micro
        let support = self.apps.lock().unwrap().as_ref().map(|a| a.supported.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(true);
        if !support {
            let mut m = self.master.lock().unwrap();
            if m.is_none() {
                *m = Some(DeviceAudio::start(self.audio_seconds(), false));
            }
        }
        let mut tracks: Vec<(String, Vec<i16>)> = self.apps.lock().unwrap().as_ref().map(|a| a.collect(v0, v1)).unwrap_or_default();
        if let Some(m) = self.master.lock().unwrap().as_ref() {
            tracks.push(("Son du PC".into(), m.ring.get(v0, v1)));
        }
        if tracks.is_empty() {
            // rien n'a fait de bruit : une piste silencieuse pour garder un fichier standard
            tracks.push(("Son du PC".into(), vec![0i16; ((v1 - v0) * RATE as f64) as usize * CH]));
        }
        if let Some(m) = self.mic.lock().unwrap().as_ref() {
            tracks.push(("Micro".into(), m.ring.get(v0, v1)));
        }
        let mut audio = Vec::new();
        for (title, pcm) in &tracks {
            let frames = aenc::encode(pcm).map_err(|e| format!("son ({title}) : {e}"))?;
            audio.push(mp4::Audio { title: title.clone(), frames, kbps: 192 });
        }
        let params = self.params.lock().unwrap().clone();
        let refs: Vec<(f64, &[u8])> = packets.iter().map(|p| (p.0, p.1.as_slice())).collect();
        let video = mp4::Video::from_packets(w, h, fps, &refs, (&params.0, &params.1));
        mp4::write(&out, &video, &audio).map_err(|e| format!("écriture du clip : {e}"))?;

        if let Ok((px, tw, th)) = rx.recv_timeout(Duration::from_millis(1500)) {
            let _ = image::save(&thumbs_dir().join(format!("Clip_{stamp}.jpg")), &px, tw, th, Some(544));
        }
        *self.thumb_req.lock().unwrap() = None;
        let names: Vec<String> = tracks.iter().map(|t| t.0.clone()).collect();
        clip_index_set(&out, dur, &names);
        Ok((out.to_string_lossy().into_owned(), dur))
    }
}

/// Une seule écriture à la fois du fichier des clips.
pub static INDEX_LOCK: Mutex<()> = Mutex::new(());

/// Petites infos par clip (durée, pistes) : même fichier que FlashRec 1.
pub fn clip_index_set(path: &Path, duration: f64, tracks: &[String]) {
    let _g = INDEX_LOCK.lock().unwrap();
    let f = local_dir().join("clips.json");
    let mut data: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&f)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let apps: Vec<&String> = tracks.iter().filter(|t| *t != "Micro" && *t != "Son du PC").collect();
    let key: String = path.file_name().unwrap().to_string_lossy().into();
    // garde ce qui a été ajouté au clip (favori)
    let mut e = data.remove(&key).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    e.insert("duration".into(), duration.into());
    e.insert("tracks".into(), serde_json::json!(tracks));
    e.insert("apps".into(), serde_json::json!(apps));
    data.insert(key, serde_json::Value::Object(e));
    let _ = std::fs::write(&f, serde_json::to_string(&data).unwrap_or_default());
}
