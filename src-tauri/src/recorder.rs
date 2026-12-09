//! Enregistreur « replay » : FFmpeg filme en continu (GPU) dans des segments de 2 s sur disque.
//! Sur la touche, on assemble les N dernières secondes en MP4 (vidéo copiée : instantané, sans perte).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::audio::ring::{CH, RATE};
use crate::audio::{AppAudio, DeviceAudio};
use crate::config::{Config, local_dir};
use crate::ffmpeg;
use crate::wincapture::{find_window, friendly_name, window_alive};

pub const SEG_TIME: f64 = 2.0;
pub const BUFFER_SECONDS: f64 = 310.0;

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

pub fn buffer_dir() -> PathBuf {
    local_dir().join("buffer2")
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
    base: f64,
    first_frame: Option<f64>,
    cur_hwnd: isize,
    enc_idx: usize,
    app_fail_until: f64,
}

pub struct Recorder {
    app: AppHandle,
    cfg: Arc<Config>,
    pub ffmpeg: Option<PathBuf>,
    st: Mutex<St>,
    proc: Mutex<Option<Child>>,
    log: Mutex<VecDeque<String>>,
    save_lock: Mutex<()>,
    apps: Mutex<Option<AppAudio>>,
    mic: Mutex<Option<DeviceAudio>>,
    master: Mutex<Option<DeviceAudio>>,
}

struct Seg {
    name: String,
    start: f64,
    end: f64,
}

fn encoders(codec: &str) -> Vec<&'static str> {
    if codec == "hevc" {
        vec!["hevc_nvenc", "hevc_amf", "hevc_qsv", "libx265", "h264_nvenc", "libx264", "libopenh264"]
    } else {
        vec!["h264_nvenc", "h264_amf", "h264_qsv", "libx264", "libopenh264"]
    }
}

/// Encodeurs réellement utilisables sur ce PC (testés une fois, puis mémorisés).
fn usable_encoders(ff: &PathBuf, codec: &str) -> Vec<&'static str> {
    let v: Vec<&'static str> = encoders(codec).into_iter().filter(|e| crate::editor::has_encoder(ff, e)).collect();
    if v.is_empty() { vec!["libx264"] } else { v }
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

/// L'encodeur lui-même a refusé de démarrer (et pas la capture d'écran) ?
fn encoder_failed(log: &std::collections::VecDeque<String>) -> bool {
    log.iter().any(|l| {
        l.contains("Error while opening encoder") || l.contains("OpenEncodeSession") || l.contains("MFX session")
            || l.contains("Could not open encoder") || l.contains("Cannot load") || l.contains("No capable devices found")
            || l.contains("DLL amfrt64.dll failed")
    })
}

pub fn quality_q(q: &str) -> u32 {
    match q {
        "balanced" => 23,
        "ultra" => 15,
        _ => 19,
    }
}

impl Recorder {
    pub fn new(app: AppHandle, cfg: Arc<Config>) -> Arc<Self> {
        let ff = ffmpeg::find_ffmpeg(&cfg.get_str("ffmpeg_path"));
        for d in [buffer_dir(), temp_dir(), thumbs_dir()] {
            let _ = std::fs::create_dir_all(d);
        }
        Arc::new(Recorder {
            app,
            cfg,
            ffmpeg: ff,
            st: Mutex::new(St {
                running: false,
                generation: 0,
                status: Status { state: "paused".into(), msg: "En pause".into(), desc: String::new(), encoder: String::new() },
                base: 0.0,
                first_frame: None,
                cur_hwnd: 0,
                enc_idx: 0,
                app_fail_until: 0.0,
            }),
            proc: Mutex::new(None),
            log: Mutex::new(VecDeque::new()),
            save_lock: Mutex::new(()),
            apps: Mutex::new(None),
            mic: Mutex::new(None),
            master: Mutex::new(None),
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

    // ------------------------------------------------------------------ cycle
    pub fn start(self: &Arc<Self>) {
        self.kill_proc();
        let generation = {
            let mut st = self.st.lock().unwrap();
            st.running = true;
            st.generation += 1;
            st.generation
        };
        if self.ffmpeg.is_none() {
            self.set_status("error", "FFmpeg introuvable : réinstalle FlashRec.");
            return;
        }
        self.set_status("starting", "Démarrage de l'enregistrement…");
        {
            let mut apps = self.apps.lock().unwrap();
            if apps.is_none() {
                *apps = Some(AppAudio::start(self.audio_seconds()));
            }
        }
        self.apply_mic();
        let me = self.clone();
        thread::spawn(move || me.run_video(generation));
    }

    pub fn stop(&self) {
        {
            let mut st = self.st.lock().unwrap();
            st.running = false;
            st.generation += 1;
        }
        self.kill_proc();
        *self.apps.lock().unwrap() = None;
        *self.mic.lock().unwrap() = None;
        *self.master.lock().unwrap() = None;
        self.set_status("paused", "En pause");
    }

    /// La mémoire audio ne garde que la durée choisie (+ marge) ; la vidéo, elle, est sur disque.
    fn audio_seconds(&self) -> f64 {
        self.cfg.get_u64("save_seconds") as f64 + 25.0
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

    fn kill_proc(&self) {
        let child = self.proc.lock().unwrap().take();
        if let Some(mut c) = child {
            if let Some(si) = c.stdin.as_mut() {
                let _ = si.write_all(b"q");
                let _ = si.flush();
            }
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(3) {
                if let Ok(Some(_)) = c.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn pick_source(&self) {
        let mode = self.cfg.get_str("capture_mode");
        let exe = self.cfg.get_str("capture_exe");
        let mut st = self.st.lock().unwrap();
        st.cur_hwnd = 0;
        if mode == "app" && !exe.is_empty() {
            let name = friendly_name(&exe);
            if now() < st.app_fail_until {
                st.status.desc = format!("Écran entier ({name} ne se laisse pas filmer, nouvel essai bientôt)");
                return;
            }
            st.cur_hwnd = find_window(&exe);
            st.status.desc = if st.cur_hwnd != 0 { name } else { format!("Écran entier, en attendant {name}") };
        } else {
            st.status.desc = format!("Écran {}", self.cfg.get_u64("monitor") + 1);
        }
    }

    fn video_args(&self, encoder: &str, hwnd: isize, base: f64) -> Vec<String> {
        let fps = self.cfg.get_u64("fps").max(1);
        let q = quality_q(&self.cfg.get_str("quality"));
        let base_us = (base * 1e6) as i64;
        let grab = if hwnd != 0 {
            format!("gfxcapture=hwnd={hwnd}:max_framerate={fps}:width=-2:height=-2:resize_mode=scale_aspect:capture_cursor=1")
        } else {
            format!("ddagrab=output_idx={}:framerate={fps}:draw_mouse=1", self.cfg.get_u64("monitor"))
        };
        let src = format!("{grab},settb=1/90000,setpts=(RTCTIME-{base_us})/(TB*1000000),fps={fps}");
        let gpu_direct = encoder.ends_with("_nvenc") || encoder.ends_with("_amf");
        let vf = if gpu_direct {
            format!("{src},showinfo[v]")
        } else {
            format!("{src},hwdownload,format=bgra,showinfo,format={}[v]", if encoder.ends_with("_qsv") { "nv12" } else { "yuv420p" })
        };
        let g = fps.to_string();
        let qs = q.to_string();
        let enc: Vec<String> = match encoder {
            e if e.ends_with("_nvenc") => vec!["-c:v", e, "-preset", "p4", "-tune", "hq", "-rc", "vbr", "-cq", &qs, "-b:v", "0",
                "-bf", "0", "-spatial-aq", "1", "-g", &g],
            e if e.ends_with("_amf") => vec!["-c:v", e, "-quality", "balanced", "-rc", "cqp", "-qp_i", &qs, "-qp_p", &qs, "-g", &g],
            e if e.ends_with("_qsv") => vec!["-c:v", e, "-global_quality", &qs, "-g", &g],
            "libopenh264" => vec!["-c:v", "libopenh264", "-b:v", "14M", "-g", &g],
            e => vec!["-c:v", e, "-preset", "veryfast", "-crf", &qs, "-bf", "0", "-g", &g],
        }
        .into_iter()
        .map(String::from)
        .collect();
        let n_list = (BUFFER_SECONDS / SEG_TIME).ceil() as u32 + 3;
        let bd = buffer_dir();
        let mut a: Vec<String> = ["-hide_banner", "-nostats", "-loglevel", "info", "-y", "-filter_complex"]
            .into_iter()
            .map(String::from)
            .collect();
        a.push(vf);
        a.extend(["-map", "[v]", "-fps_mode", "passthrough"].map(String::from));
        a.extend(enc);
        a.extend([
            "-f".into(), "segment".into(), "-segment_time".into(), SEG_TIME.to_string(), "-segment_wrap".into(),
            (n_list + 12).to_string(), "-segment_list".into(), bd.join("list.csv").to_string_lossy().into(),
            "-segment_list_type".into(), "csv".into(), "-segment_list_size".into(), n_list.to_string(),
            bd.join("seg%04d.ts").to_string_lossy().into(),
        ]);
        a
    }

    fn run_video(self: Arc<Self>, generation: u64) {
        let ff = self.ffmpeg.clone().unwrap();
        let mut fails = 0u32;
        loop {
            {
                let st = self.st.lock().unwrap();
                if !st.running || st.generation != generation {
                    return;
                }
            }
            if let Ok(rd) = std::fs::read_dir(buffer_dir()) {
                for e in rd.flatten() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
            self.pick_source();
            let base = now();
            let (hwnd, enc) = {
                let mut st = self.st.lock().unwrap();
                st.base = base;
                st.first_frame = None;
                let list = usable_encoders(&ff, &self.cfg.get_str("codec"));
                if st.enc_idx >= list.len() {
                    st.enc_idx = 0;
                }
                st.status.encoder = list[st.enc_idx].to_string();
                (st.cur_hwnd, list[st.enc_idx])
            };
            self.log.lock().unwrap().clear();
            let spawned = ffmpeg::command(&ff)
                .args(self.video_args(enc, hwnd, base))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn();
            let mut child = match spawned {
                Ok(c) => c,
                Err(e) => {
                    // on ne s'arrête jamais : nouvel essai dans quelques secondes
                    log_event(&format!("FFmpeg ne démarre pas : {e}"));
                    self.set_status("error", &format!("FFmpeg ne démarre pas : {e}"));
                    thread::sleep(Duration::from_secs(3));
                    continue;
                }
            };
            ffmpeg::tie_to_app(&child);
            let stderr = child.stderr.take().unwrap();
            *self.proc.lock().unwrap() = Some(child);

            // lecture de la sortie de FFmpeg : 1re image = l'enregistrement tourne vraiment
            let me = self.clone();
            let reader = thread::spawn(move || {
                let re = regex::Regex::new(r"pts_time:([\d.]+)").unwrap();
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let first = me.st.lock().unwrap().first_frame.is_none();
                    if line.contains("pts_time:") {
                        if first {
                            if let Some(c) = re.captures(&line) {
                                me.st.lock().unwrap().first_frame = c[1].parse().ok();
                                me.set_status("rec", "Enregistrement en continu");
                            }
                        }
                    } else if !line.contains("showinfo") && !line.trim().is_empty() {
                        let mut l = me.log.lock().unwrap();
                        l.push_back(line.trim().to_string());
                        if l.len() > 40 {
                            l.pop_front();
                        }
                    }
                }
            });

            let started = Instant::now();
            let mut switch = false;
            let mut last_check = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(100));
                let mut guard = self.proc.lock().unwrap();
                let Some(c) = guard.as_mut() else {
                    return; // arrêté par stop()
                };
                if let Ok(Some(_)) = c.try_wait() {
                    guard.take();
                    break;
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
                        switch = true;
                        if let Some(si) = c.stdin.as_mut() {
                            let _ = si.write_all(b"q");
                            let _ = si.flush();
                        }
                    }
                }
            }
            let _ = reader.join();
            {
                let st = self.st.lock().unwrap();
                if !st.running || st.generation != generation {
                    return;
                }
            }
            if switch {
                fails = 0;
                continue;
            }
            let got_frames = self.st.lock().unwrap().first_frame.is_some();
            if hwnd != 0 && started.elapsed() < Duration::from_secs(8) {
                self.st.lock().unwrap().app_fail_until = now() + 30.0;
            } else if !got_frames && encoder_failed(&self.log.lock().unwrap()) {
                self.st.lock().unwrap().enc_idx += 1; // l'encodeur refuse de démarrer : on essaie le suivant
            }
            if got_frames && started.elapsed() > Duration::from_secs(30) {
                fails = 0; // ça tournait bien : simple coupure, on relance tout de suite
            }
            fails += 1;
            {
                let l = self.log.lock().unwrap();
                let tail: Vec<&String> = l.iter().rev().take(4).collect();
                log_event(&format!("capture arrêtée (encodeur {enc}, essai {fails}) : {}", tail.iter().rev().map(|s| s.as_str()).collect::<Vec<_>>().join(" | ")));
            }
            let err = self
                .log
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|l| l.contains("rror") || l.contains("ailed"))
                .cloned()
                .unwrap_or_default();
            self.set_status("error", &format!("Capture interrompue, relance… {}", err.chars().take(120).collect::<String>()));
            thread::sleep(Duration::from_secs(fails.min(5) as u64));
        }
    }

    // ------------------------------------------------------------------ tampon
    fn segments(&self) -> Vec<Seg> {
        let bd = buffer_dir();
        let txt = std::fs::read_to_string(bd.join("list.csv")).unwrap_or_default();
        txt.lines()
            .filter_map(|l| {
                let p: Vec<&str> = l.trim().split(',').collect();
                if p.len() >= 3 {
                    Some(Seg { name: p[0].into(), start: p[1].parse().ok()?, end: p[2].parse().ok()? })
                } else {
                    None
                }
            })
            .filter(|s| bd.join(&s.name).exists())
            .collect()
    }

    pub fn buffered_seconds(&self) -> f64 {
        let s = self.segments();
        match (s.first(), s.last()) {
            (Some(a), Some(b)) => b.end - a.start,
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
            let _ = me.app.emit("clip-saving", ());
            match me.do_save(seconds) {
                Ok((path, dur)) => {
                    let _ = me.app.emit("clip-saved", serde_json::json!({ "path": path, "duration": dur }));
                }
                Err(e) => {
                    let _ = me.app.emit("clip-failed", e);
                }
            }
        });
    }

    fn do_save(&self, seconds: f64) -> Result<(String, f64), String> {
        let ff = self.ffmpeg.clone().ok_or("FFmpeg introuvable")?;
        let (state, base, first, encoder) = {
            let st = self.st.lock().unwrap();
            (st.status.state.clone(), st.base, st.first_frame, st.status.encoder.clone())
        };
        let first = match (state.as_str(), first) {
            ("rec", Some(f)) => f,
            _ => return Err("L'enregistrement n'est pas actif.".into()),
        };
        let rel = now() - base;
        let deadline = Instant::now() + Duration::from_secs_f64(SEG_TIME * 2.0 + 2.0);
        let mut segs = self.segments();
        while segs.last().map(|s| s.end < rel - 0.05).unwrap_or(true) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100)); // on attend que le segment en cours soit fermé
            segs = self.segments();
        }
        let segs: Vec<Seg> = segs.into_iter().filter(|s| s.end > rel - seconds).collect();
        if segs.is_empty() {
            return Err("Tampon vide : attends quelques secondes après le démarrage.".into());
        }
        let v0 = segs[0].start.max(first);
        let v1 = segs.last().unwrap().end;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let tmp = temp_dir().join(format!("save_{stamp}"));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let lst = tmp.join("list.txt");
        let bd = buffer_dir();
        let body: String = segs
            .iter()
            .map(|s| format!("file '{}'\n", bd.join(&s.name).to_string_lossy().replace('\\', "/")))
            .collect();
        std::fs::write(&lst, body).map_err(|e| e.to_string())?;

        let clips = self.cfg.clips_dir();
        let out = clips.join(format!("Clip_{stamp}.mp4"));
        let dur = v1 - v0;
        let (w0, w1) = (base + v0, base + v1);

        // une piste par appli entendue, puis le micro
        let support = self.apps.lock().unwrap().as_ref().map(|a| a.supported.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(true);
        if !support {
            let mut m = self.master.lock().unwrap();
            if m.is_none() {
                *m = Some(DeviceAudio::start(self.audio_seconds(), false));
            }
        }
        let mut tracks: Vec<(String, Vec<i16>)> =
            self.apps.lock().unwrap().as_ref().map(|a| a.collect(w0, w1)).unwrap_or_default();
        if let Some(m) = self.master.lock().unwrap().as_ref() {
            tracks.push(("Son du PC".into(), m.ring.get(w0, w1)));
        }
        if tracks.is_empty() {
            // rien n'a fait de bruit : une piste silencieuse pour garder un fichier standard
            tracks.push(("Son du PC".into(), vec![0i16; ((w1 - w0) * RATE as f64) as usize * CH]));
        }
        if let Some(m) = self.mic.lock().unwrap().as_ref() {
            tracks.push(("Micro".into(), m.ring.get(w0, w1)));
        }
        let hevc = encoder.starts_with("hevc") || encoder == "libx265";
        let mut args: Vec<String> = ["-y", "-v", "error", "-f", "concat", "-safe", "0", "-i"].map(String::from).to_vec();
        args.push(lst.to_string_lossy().into());
        let mut maps: Vec<String> = vec!["-map".into(), "0:v".into()];
        let mut meta: Vec<String> = Vec::new();
        for (i, (title, pcm)) in tracks.iter().enumerate() {
            let raw = tmp.join(format!("a{i}.raw"));
            let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(&raw, bytes).map_err(|e| e.to_string())?;
            args.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-i"].map(String::from));
            args.push(raw.to_string_lossy().into());
            maps.extend(["-map".to_string(), format!("{}:a", i + 1)]);
            meta.extend([format!("-metadata:s:a:{i}"), format!("title={title}")]);
        }
        args.extend(maps);
        args.extend(["-c:v", "copy", "-tag:v", if hevc { "hvc1" } else { "avc1" }, "-c:a", "aac", "-b:a", "256k"].map(String::from));
        args.extend(meta);
        args.extend(["-movflags".to_string(), "+faststart".to_string(), out.to_string_lossy().into()]);
        let r = ffmpeg::run(&ff, &args).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&tmp);
        if !r.status.success() || !out.exists() {
            let e = String::from_utf8_lossy(&r.stderr);
            return Err(format!("FFmpeg : {}", e.lines().last().unwrap_or("échec inconnu")));
        }
        let d = ffmpeg::duration(&ff, &out).unwrap_or(dur);
        ffmpeg::thumbnail(&ff, &out, &thumbs_dir().join(format!("Clip_{stamp}.jpg")), (d / 2.0).min(1.0));
        let names: Vec<String> = tracks.iter().map(|t| t.0.clone()).collect();
        clip_index_set(&out, d, &names);
        Ok((out.to_string_lossy().into_owned(), d))
    }
}

/// Petites infos par clip (durée, pistes) : même fichier que FlashRec 1.
pub fn clip_index_set(path: &Path, duration: f64, tracks: &[String]) {
    let f = local_dir().join("clips.json");
    let mut data: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&f)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let apps: Vec<&String> = tracks.iter().filter(|t| *t != "Micro" && *t != "Son du PC").collect();
    data.insert(
        path.file_name().unwrap().to_string_lossy().into(),
        serde_json::json!({ "duration": duration, "tracks": tracks, "apps": apps }),
    );
    let _ = std::fs::write(&f, serde_json::to_string(&data).unwrap_or_default());
}
