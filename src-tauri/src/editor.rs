//! Éditeur : infos du fichier, préparation (pistes audio + images de la frise),
//! sauvegarde de la découpe, exports (Discord à poids garanti, haute qualité, max, personnalisé).

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::ffmpeg;
use crate::library;
use crate::recorder::{clip_index_set, temp_dir};

#[derive(Serialize, Clone, Debug)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub tracks: Vec<String>,
    pub size: u64,
    pub mtime: f64,
}

/// Lit « ffmpeg -i » : durée, image, pistes audio et leur nom.
pub fn media_info(ff: &PathBuf, p: &Path) -> Result<MediaInfo, String> {
    let out = ffmpeg::run(ff, &["-hide_banner".into(), "-i".into(), p.to_string_lossy().into()]).map_err(|e| e.to_string())?;
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    let re_d = regex::Regex::new(r"Duration: (\d+):(\d+):([\d.]+)").unwrap();
    let duration = re_d
        .captures(&err)
        .map(|c| c[1].parse::<f64>().unwrap_or(0.0) * 3600.0 + c[2].parse::<f64>().unwrap_or(0.0) * 60.0 + c[3].parse::<f64>().unwrap_or(0.0))
        .ok_or("Fichier vidéo illisible")?;
    let (mut width, mut height, mut fps) = (1920, 1080, 60.0);
    let re_v = regex::Regex::new(r"Video: .*?, (\d{2,5})x(\d{2,5})").unwrap();
    let re_f = regex::Regex::new(r"([\d.]+) fps").unwrap();
    let mut tracks = Vec::new();
    let lines: Vec<&str> = err.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.contains("Stream #") && l.contains("Video:") {
            if let Some(c) = re_v.captures(l) {
                width = c[1].parse().unwrap_or(1920);
                height = c[2].parse().unwrap_or(1080);
            }
            if let Some(c) = re_f.captures(l) {
                fps = c[1].parse().unwrap_or(60.0);
            }
        }
        if l.contains("Stream #") && l.contains("Audio:") {
            let mut name = format!("Piste {}", tracks.len() + 1);
            for m in lines.iter().skip(i + 1).take(6) {
                if m.contains("Stream #") {
                    break;
                }
                let t = m.trim();
                if let Some(v) = t.strip_prefix("title").or_else(|| t.strip_prefix("name")).filter(|v| v.trim_start().starts_with(':')) {
                    name = v.trim_start().trim_start_matches(':').trim().to_string();
                    break;
                }
            }
            tracks.push(name);
        }
    }
    let md = p.metadata().map_err(|e| e.to_string())?;
    let mtime = md.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    Ok(MediaInfo { duration, width, height, fps, tracks, size: md.len(), mtime })
}

fn editor_tmp() -> PathBuf {
    let d = temp_dir().join("editor");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Vide les fichiers temporaires de l'éditeur (appelé à l'ouverture d'un clip).
pub fn clean_tmp() {
    if let Ok(rd) = std::fs::read_dir(editor_tmp()) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

static SESSION: AtomicU32 = AtomicU32::new(0);

/// Chaque piste en WAV (lecture dans l'éditeur, volume par piste) — 48 kHz stéréo.
pub fn extract_tracks(ff: &PathBuf, p: &Path, n: usize) -> Result<Vec<String>, String> {
    extract_tracks_in(ff, p, n, &editor_tmp())
}

/// Pareil, dans un dossier au choix (le lecteur a le sien, pour ne pas gêner l'éditeur).
pub fn extract_tracks_in(ff: &PathBuf, p: &Path, n: usize, dir: &Path) -> Result<Vec<String>, String> {
    let _ = std::fs::create_dir_all(dir);
    if n == 0 {
        return Ok(vec![]);
    }
    let id = SESSION.fetch_add(1, Ordering::Relaxed);
    let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into(), "-i".into(), p.to_string_lossy().into()];
    let mut outs = Vec::new();
    for i in 0..n {
        let o = dir.join(format!("s{id}_a{i}.wav"));
        args.extend(["-map".into(), format!("0:a:{i}"), "-ac".into(), "2".into(), "-ar".into(), "48000".into(), "-c:a".into(), "pcm_s16le".into()]);
        args.push(o.to_string_lossy().into());
        outs.push(o.to_string_lossy().to_string());
    }
    let r = ffmpeg::run(ff, &args).map_err(|e| e.to_string())?;
    if !r.status.success() {
        return Err(String::from_utf8_lossy(&r.stderr).lines().last().unwrap_or("échec").to_string());
    }
    Ok(outs)
}

/// Petites images réparties sur le clip, pour la frise de la timeline.
pub fn extract_frames(ff: &PathBuf, p: &Path, duration: f64, count: u32) -> Vec<String> {
    let id = SESSION.fetch_add(1, Ordering::Relaxed);
    let pat = editor_tmp().join(format!("s{id}_f%02d.jpg"));
    let args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(), "-skip_frame".into(), "nokey".into(), "-i".into(), p.to_string_lossy().into(),
        "-vf".into(), format!("fps={:.4},scale=-2:72", count as f64 / duration.max(0.1)), "-frames:v".into(), count.to_string(),
        "-q:v".into(), "5".into(), pat.to_string_lossy().into(),
    ];
    let _ = ffmpeg::run(ff, &args);
    (1..=count)
        .map(|i| editor_tmp().join(format!("s{id}_f{i:02}.jpg")))
        .filter(|f| f.exists())
        .map(|f| f.to_string_lossy().to_string())
        .collect()
}

// ================================================================== export
#[derive(Deserialize, Clone, Debug)]
pub struct ExportSettings {
    pub preset: String, // discord | hq | max | custom
    pub t_in: f64,
    pub t_out: f64,
    pub volumes: Vec<f64>,
    pub target_mb: f64, // 0 = poids libre
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub priority: String, // sharp | smooth
    pub sharpen: bool,
    pub codec: String, // h264 | hevc | av1 (poids libre)
    pub cq: u32,
}

#[derive(Serialize, Clone, Debug)]
pub struct Plan {
    pub mode: String, // size | quality
    pub dur: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub v_kbps: f64,
    pub a_kbps: u32,
    pub codec: String,
    pub cq: u32,
    pub bpp: f64,
    pub limit: f64,
    pub audio: bool,
    pub text: String,
}

const BPP_MIN: f64 = 0.045;

fn width_for(h: u32, sw: u32, sh: u32) -> u32 {
    ((h as f64 * sw as f64 / sh as f64 / 2.0).round() as u32) * 2
}

fn quality_word(bpp: f64) -> &'static str {
    if bpp >= 0.09 {
        "excellente"
    } else if bpp >= 0.06 {
        "très bonne"
    } else if bpp >= BPP_MIN {
        "bonne"
    } else if bpp >= 0.03 {
        "correcte"
    } else {
        "faible — raccourcis le clip"
    }
}

/// Paramètres finaux (sans rien encoder) : sert aussi à l'estimation affichée.
pub fn plan(s: &ExportSettings, info: &MediaInfo) -> Plan {
    let dur = (s.t_out - s.t_in).max(0.1);
    let (sh, sw) = (info.height, info.width);
    let sfps = info.fps.round().max(1.0);
    let n_audio = s.volumes.iter().filter(|v| **v > 0.001).count();
    let mut p = Plan {
        mode: "quality".into(), dur, width: sw, height: sh, fps: sfps, v_kbps: 0.0, a_kbps: 192, codec: "h264".into(), cq: 18,
        bpp: 0.0, limit: 0.0, audio: n_audio > 0, text: String::new(),
    };
    match s.preset.as_str() {
        "hq" => {}
        "max" => {
            p.codec = "hevc".into();
            p.cq = 14;
            p.a_kbps = 320;
        }
        "custom" if s.target_mb <= 0.0 => {
            p.codec = s.codec.clone();
            p.cq = s.cq;
            p.height = s.height.unwrap_or(sh);
            p.fps = s.fps.unwrap_or(sfps).min(sfps);
        }
        _ => {
            let a = if n_audio == 0 { 0 } else if dur <= 60.0 { 128 } else if dur <= 180.0 { 96 } else { 64 };
            let total_kbps = s.target_mb * 1_000_000.0 * 8.0 / 1000.0 * 0.96 / dur;
            let v = ((total_kbps - a as f64) * 0.985).max(60.0);
            let (mut h, mut f);
            if let Some(hh) = s.height {
                h = hh;
                f = s.fps.unwrap_or(sfps).min(sfps);
            } else {
                let ladder: &[(u32, f64)] = if s.priority == "smooth" {
                    &[(1080, 60.0), (720, 60.0), (540, 60.0), (480, 60.0), (480, 30.0), (360, 30.0)]
                } else {
                    &[(1080, 60.0), (1080, 30.0), (900, 30.0), (720, 30.0), (540, 30.0), (480, 30.0), (360, 30.0)]
                };
                let mut cands: Vec<(u32, f64)> = Vec::new();
                for (h0, f0) in ladder {
                    let c = ((*h0).min(sh), f0.min(sfps));
                    if !cands.contains(&c) {
                        cands.push(c);
                    }
                }
                (h, f) = *cands.last().unwrap();
                for (h1, f1) in &cands {
                    if v * 1000.0 / (width_for(*h1, sw, sh) as f64 * *h1 as f64 * f1) >= BPP_MIN {
                        (h, f) = (*h1, *f1);
                        break;
                    }
                }
            }
            p.mode = "size".into();
            p.height = h;
            p.fps = f;
            p.v_kbps = v;
            p.a_kbps = a;
            p.limit = s.target_mb * 1_000_000.0;
        }
    }
    p.width = width_for(p.height, sw, sh);
    if p.mode == "size" {
        p.bpp = p.v_kbps * 1000.0 / (p.width as f64 * p.height as f64 * p.fps);
        p.text = format!("{}p · {} i/s · {:.1} Mb/s · qualité {}", p.height, p.fps, p.v_kbps / 1000.0, quality_word(p.bpp));
    } else {
        let n = match p.codec.as_str() {
            "hevc" => "HEVC",
            "av1" => "AV1",
            _ => "H.264",
        };
        p.text = format!("{}p · {} i/s · {n} · poids libre", p.height, p.fps);
    }
    p
}

/// Un travail FFmpeg en cours (export ou sauvegarde), annulable.
#[derive(Default)]
pub struct Job {
    pid: Mutex<Option<u32>>,
    cancel: std::sync::atomic::AtomicBool,
}

impl Job {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(pid) = *self.pid.lock().unwrap() {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(ffmpeg::CREATE_NO_WINDOW)
                .status();
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Serialize, Clone)]
struct Progress {
    pct: u32,
    text: String,
}

/// Lance FFmpeg avec -progress, émet l'avancement entre lo et hi %.
fn run_progress(app: &AppHandle, job: &Job, ff: &PathBuf, args: &[String], dur: f64, lo: f64, hi: f64, stage: &str) -> Result<(), String> {
    let mut full: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-nostats".into(), "-progress".into(), "pipe:1".into()];
    full.extend_from_slice(args);
    let mut child = ffmpeg::command(ff)
        .args(&full)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    ffmpeg::tie_to_app(&child);
    *job.pid.lock().unwrap() = Some(child.id());
    let mut stderr = child.stderr.take().unwrap();
    let errt = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let stdout = child.stdout.take().unwrap();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = us.trim().parse::<f64>() {
                let frac = (us / 1e6 / dur).clamp(0.0, 1.0);
                let _ = app.emit("job-progress", Progress { pct: (lo + (hi - lo) * frac) as u32, text: stage.into() });
            }
        }
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    *job.pid.lock().unwrap() = None;
    let err = errt.join().unwrap_or_default();
    if job.cancelled() {
        return Err("annulé".into());
    }
    if !st.success() {
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("erreur inconnue");
        return Err(format!("FFmpeg : {last}"));
    }
    Ok(())
}

fn unique(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().unwrap().to_string_lossy().to_string();
    let ext = p.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let mut i = 2;
    loop {
        let c = p.with_file_name(format!("{stem} ({i}).{ext}"));
        if !c.exists() {
            return c;
        }
        i += 1;
    }
}

/// Le GPU sait-il encoder ce format ? (essai d'une image, mémorisé)
pub fn has_encoder(ff: &PathBuf, enc: &str) -> bool {
    static CACHE: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());
    if let Some((_, ok)) = CACHE.lock().unwrap().iter().find(|(e, _)| e == enc) {
        return *ok;
    }
    let args: Vec<String> = ["-v", "error", "-f", "lavfi", "-i", "color=black:s=256x256:d=0.1", "-frames:v", "1", "-c:v", enc, "-f", "null", "-"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let ok = ffmpeg::run(ff, &args).map(|o| o.status.success()).unwrap_or(false);
    CACHE.lock().unwrap().push((enc.into(), ok));
    ok
}

/// Encodeur « qualité constante » : GPU si possible, sinon processeur.
fn quality_encoder(ff: &PathBuf, codec: &str, cq: u32) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let (nv, cpu) = match codec {
        "hevc" => ("hevc_nvenc", "libx265"),
        "av1" => ("av1_nvenc", "libsvtav1"),
        _ => ("h264_nvenc", "libx264"),
    };
    if has_encoder(ff, nv) {
        let mut v = s(&["-c:v", nv]);
        if codec == "hevc" {
            v.extend(s(&["-profile:v", "main", "-tag:v", "hvc1"]));
        } else if codec == "h264" {
            v.extend(s(&["-profile:v", "high"]));
        }
        v.extend(s(&["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-cq", &cq.to_string(), "-b:v", "0", "-spatial-aq", "1",
            "-temporal-aq", "1", "-rc-lookahead", "32", "-bf", "3"]));
        return v;
    }
    for (gpu, c) in [("_amf", codec), ("_qsv", codec)] {
        let name = format!("{}{gpu}", if c == "hevc" { "hevc" } else if c == "av1" { "av1" } else { "h264" });
        if has_encoder(ff, &name) {
            let mut v = vec!["-c:v".into(), name.clone()];
            if gpu == "_amf" {
                v.extend(s(&["-rc", "cqp", "-qp_i", &cq.to_string(), "-qp_p", &(cq + 2).to_string(), "-quality", "quality"]));
            } else {
                v.extend(s(&["-global_quality", &cq.to_string(), "-preset", "slower"]));
            }
            if c == "hevc" {
                v.extend(s(&["-tag:v", "hvc1"]));
            }
            return v;
        }
    }
    let mut v = s(&["-c:v", cpu, "-preset", "medium", "-crf", &(cq + 2).to_string()]);
    if codec == "hevc" {
        v.extend(s(&["-tag:v", "hvc1"]));
    }
    v
}

pub fn export(app: &AppHandle, job: &Job, ff: &PathBuf, src: &Path, info: &MediaInfo, s: &ExportSettings, exports_dir: &Path) -> Result<String, String> {
    let p = plan(s, info);
    let dur = p.dur;
    let suffix = match s.preset.as_str() {
        "discord" => "discord",
        "hq" => "HQ",
        "max" => "MAX",
        _ => "perso",
    };
    std::fs::create_dir_all(exports_dir).map_err(|e| e.to_string())?;
    let out = unique(exports_dir.join(format!("{}_{suffix}.mp4", src.file_stem().unwrap().to_string_lossy())));
    let out_s = out.to_string_lossy().to_string();

    // filtres image
    let mut vf: Vec<String> = Vec::new();
    if p.fps < info.fps - 0.5 {
        vf.push(format!("fps={}", p.fps));
    }
    let up = p.height > info.height;
    let flags = if up || p.height != info.height { "lanczos" } else { "bicubic" };
    vf.push(format!("scale={}:{}:flags={flags}:out_color_matrix=bt709:out_range=tv", p.width, p.height));
    if s.sharpen || up {
        vf.push(format!("cas=strength={}", if up { 0.6 } else { 0.45 }));
    }
    vf.push("format=yuv420p".into());
    let fc_v = format!("[0:v]{}[v]", vf.join(","));
    // son : volume par piste, mélange, limiteur si on monte le son
    let mut chains = Vec::new();
    let mut labels = Vec::new();
    let mut boost = false;
    for (i, v) in s.volumes.iter().enumerate().take(info.tracks.len()) {
        if *v > 0.001 {
            chains.push(format!("[0:a:{i}]volume={v:.2}[a{i}]"));
            labels.push(format!("[a{i}]"));
            boost |= *v > 1.0;
        }
    }
    let has_audio = !labels.is_empty();
    let mut fc = fc_v.clone();
    if has_audio {
        let last = if labels.len() >= 2 {
            chains.push(format!("{}amix=inputs={}:duration=first:normalize=0[mx]", labels.join(""), labels.len()));
            boost = true;
            "[mx]".to_string()
        } else {
            labels[0].clone()
        };
        chains.push(format!("{last}{}[a]", if boost { "alimiter=limit=0.95:level=0" } else { "anull" }));
        fc = format!("{fc};{}", chains.join(";"));
    }
    let head: Vec<String> = vec!["-ss".into(), format!("{:.3}", s.t_in), "-t".into(), format!("{dur:.3}"), "-i".into(), src.to_string_lossy().into()];
    let color: Vec<String> = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"].map(String::from).to_vec();
    let aud: Vec<String> = if has_audio {
        vec!["-map".into(), "[a]".into(), "-c:a".into(), "aac".into(), "-b:a".into(), format!("{}k", p.a_kbps), "-ar".into(), "48000".into()]
    } else {
        vec!["-an".into()]
    };
    let tail: Vec<String> = vec!["-movflags".into(), "+faststart".into(), out_s.clone()];

    if p.mode == "quality" {
        let mut a = head.clone();
        a.extend(["-filter_complex".into(), fc.clone(), "-map".into(), "[v]".into()]);
        a.extend(quality_encoder(ff, &p.codec, p.cq));
        a.extend(color.clone());
        a.extend(aud.clone());
        a.extend(tail.clone());
        run_progress(app, job, ff, &a, dur, 0.0, 100.0, "Encodage…").inspect_err(|_| {
            let _ = std::fs::remove_file(&out);
        })?;
    } else {
        // 2 passes x264 : la meilleure image possible pour un poids donné
        let pixels = p.width as f64 * p.height as f64 * p.fps * dur;
        let preset = if pixels < 2.0e9 { "slow" } else { "medium" };
        let log = temp_dir().join(format!("x264_{}", chrono::Local::now().timestamp_millis()));
        let log_s = log.to_string_lossy().to_string();
        let x264: Vec<String> = ["-c:v", "libx264", "-preset", preset, "-profile:v", "high", "-pix_fmt", "yuv420p"].map(String::from).to_vec();
        let mut v = p.v_kbps;
        let mut a1 = head.clone();
        a1.extend(["-filter_complex".into(), fc_v.clone(), "-map".into(), "[v]".into()]);
        a1.extend(x264.clone());
        a1.extend(["-b:v".into(), format!("{v:.0}k"), "-pass".into(), "1".into(), "-passlogfile".into(), log_s.clone(), "-an".into(), "-f".into(), "mp4".into(), "NUL".into()]);
        let res = (|| -> Result<(), String> {
            run_progress(app, job, ff, &a1, dur, 0.0, 45.0, "Analyse (passe 1/2)…")?;
            for attempt in 0..3 {
                let mut a2 = head.clone();
                a2.extend(["-filter_complex".into(), fc.clone(), "-map".into(), "[v]".into()]);
                a2.extend(x264.clone());
                a2.extend([
                    "-b:v".into(), format!("{v:.0}k"), "-maxrate".into(), format!("{:.0}k", v * 2.0), "-bufsize".into(),
                    format!("{:.0}k", v * 2.0), "-pass".into(), "2".into(), "-passlogfile".into(), log_s.clone(),
                ]);
                a2.extend(color.clone());
                a2.extend(aud.clone());
                a2.extend(tail.clone());
                run_progress(app, job, ff, &a2, dur, 45.0, 100.0, if attempt == 0 { "Compression (passe 2/2)…" } else { "Ajustement du poids…" })?;
                let size = out.metadata().map(|m| m.len() as f64).unwrap_or(0.0);
                if size <= p.limit * 0.995 {
                    break;
                }
                v *= 0.9 * p.limit / size;
            }
            Ok(())
        })();
        if let Ok(rd) = std::fs::read_dir(temp_dir()) {
            let base = log.file_name().unwrap().to_string_lossy().to_string();
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&base) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        if let Err(e) = res {
            let _ = std::fs::remove_file(&out);
            return Err(e);
        }
    }
    Ok(out_s)
}

#[derive(Deserialize, Clone, Debug)]
pub struct SaveTrack {
    pub index: usize,
    pub name: String,
    pub volume: f64,
}

/// Sauvegarde la découpe + le son de chaque piste dans le clip (remplacer) ou à côté (copie).
/// Vidéo copiée telle quelle si pas de découpe ; sinon ré-encodée (coupe à l'image près).
pub fn save_edit(app: &AppHandle, job: &Job, ff: &PathBuf, src: &Path, info: &MediaInfo, t_in: f64, t_out: f64, tracks: &[SaveTrack], replace: bool, quality: &str, root: &Path) -> Result<String, String> {
    let dur = (t_out - t_in).max(0.1);
    let trimmed = t_in > 0.05 || t_out < info.duration - 0.05;
    let tmp = temp_dir().join(format!("edit_{}.mp4", chrono::Local::now().timestamp_millis()));
    let mut a: Vec<String> = Vec::new();
    if trimmed {
        a.extend(["-ss".into(), format!("{t_in:.3}"), "-i".into(), src.to_string_lossy().into(), "-t".into(), format!("{dur:.3}")]);
    } else {
        a.extend(["-i".into(), src.to_string_lossy().into()]);
    }
    a.extend(["-map".into(), "0:v:0".into()]);
    if trimmed {
        let cq = crate::recorder::quality_q(quality).saturating_sub(2).max(12);
        let codec = if info_is_hevc(ff, src) { "hevc" } else { "h264" };
        a.extend(quality_encoder(ff, codec, cq));
    } else {
        a.extend(["-c:v".into(), "copy".into()]);
    }
    let mut keep: Vec<SaveTrack> = tracks.iter().filter(|t| t.volume > 0.001).cloned().collect();
    if keep.is_empty() && !tracks.is_empty() {
        keep.push(SaveTrack { index: tracks[0].index, name: "Muet".into(), volume: 0.0 });
    }
    for (k, t) in keep.iter().enumerate() {
        a.extend(["-map".into(), format!("0:a:{}", t.index)]);
        if trimmed || (t.volume - 1.0).abs() > 0.001 {
            a.extend([format!("-c:a:{k}"), "aac".into(), format!("-b:a:{k}"), "256k".into()]);
            if (t.volume - 1.0).abs() > 0.001 {
                a.extend([format!("-filter:a:{k}"), format!("volume={:.3}", t.volume)]);
            }
        } else {
            a.extend([format!("-c:a:{k}"), "copy".into()]);
        }
        a.extend([format!("-metadata:s:a:{k}"), format!("title={}", t.name)]);
    }
    a.extend(["-movflags".into(), "+faststart".into(), tmp.to_string_lossy().into()]);
    run_progress(app, job, ff, &a, dur, 0.0, 99.0, "Sauvegarde du clip…").inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;

    let target = if replace {
        src.to_path_buf()
    } else {
        let stem = src.file_stem().unwrap().to_string_lossy().to_string();
        let mut n = 1;
        let mut t = src.with_file_name(format!("{stem} (modifié).mp4"));
        while t.exists() {
            n += 1;
            t = src.with_file_name(format!("{stem} (modifié {n}).mp4"));
        }
        t
    };
    // le lecteur peut encore tenir le fichier quelques instants : on réessaie
    let mut last = String::new();
    for _ in 0..20 {
        match std::fs::rename(&tmp, &target).or_else(|_| std::fs::copy(&tmp, &target).map(|_| ()).and_then(|_| std::fs::remove_file(&tmp))) {
            Ok(()) => {
                last.clear();
                break;
            }
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
    }
    if !last.is_empty() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Impossible d'écrire le clip : {last}"));
    }
    let _ = std::fs::remove_file(library::thumb_file(&target, root));
    if let Ok(ni) = media_info(ff, &target) {
        clip_index_set(&target, ni.duration, &ni.tracks);
    }
    Ok(target.to_string_lossy().to_string())
}

fn info_is_hevc(ff: &PathBuf, p: &Path) -> bool {
    ffmpeg::run(ff, &["-hide_banner".into(), "-i".into(), p.to_string_lossy().into()])
        .map(|o| String::from_utf8_lossy(&o.stderr).contains("Video: hevc"))
        .unwrap_or(false)
}

pub type SharedJob = Arc<Mutex<Option<Arc<Job>>>>;
