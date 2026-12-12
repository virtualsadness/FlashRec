//! Éditeur : infos du fichier, préparation (pistes audio + images de la frise),
//! sauvegarde de la découpe, exports (Discord à poids garanti, haute qualité, max, personnalisé).
//! Tout passe par Windows (Media Foundation + carte graphique) : aucun programme externe.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::library;
use crate::native::capture::Gpu;
use crate::native::reader::{self, Reader};
use crate::native::venc::{Packet, VideoEnc};
use crate::native::{aenc, mp4};
use crate::recorder::{clip_index_set, now, temp_dir};

#[derive(Serialize, Clone, Debug)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub tracks: Vec<String>,
    pub size: u64,
    pub mtime: f64,
    #[serde(skip)]
    pub h264: bool,
    #[serde(skip)]
    pub bt601: bool,
}

/// Infos lues directement dans le MP4 : durée, image, pistes audio et leur nom.
pub fn media_info(p: &Path) -> Result<MediaInfo, String> {
    let pr = reader::probe(p)?;
    let md = p.metadata().map_err(|e| e.to_string())?;
    let mtime = md.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    Ok(MediaInfo { duration: pr.duration, width: pr.width, height: pr.height, fps: pr.fps, tracks: pr.tracks, size: md.len(), mtime, h264: pr.h264, bt601: pr.bt601 })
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

fn com() {
    crate::audio::wasapi::co_init();
    crate::native::venc::mf_start();
}

/// Chaque piste en WAV (lecture dans l'éditeur, volume par piste) — 48 kHz stéréo.
pub fn extract_tracks(p: &Path, n: usize) -> Result<Vec<String>, String> {
    extract_tracks_in(p, n, &editor_tmp())
}

/// Pareil, dans un dossier au choix (le lecteur a le sien, pour ne pas gêner l'éditeur).
pub fn extract_tracks_in(p: &Path, n: usize, dir: &Path) -> Result<Vec<String>, String> {
    com();
    let _ = std::fs::create_dir_all(dir);
    let id = SESSION.fetch_add(1, Ordering::Relaxed);
    let mut outs = Vec::new();
    for i in 0..n {
        let pcm = reader::audio_track(p, i, 0.0, None).map_err(|e| format!("son : {e}"))?;
        let o = dir.join(format!("s{id}_a{i}.wav"));
        reader::write_wav(&o, &pcm).map_err(|e| e.to_string())?;
        outs.push(o.to_string_lossy().to_string());
    }
    Ok(outs)
}

/// Petites images réparties sur le clip, pour la frise de la timeline.
pub fn extract_frames(p: &Path, duration: f64, count: u32) -> Vec<String> {
    com();
    let id = SESSION.fetch_add(1, Ordering::Relaxed);
    let pr = reader::probe(p).ok();
    let w = pr.map(|i| (72 * i.width / i.height.max(1)).max(2)).unwrap_or(128);
    let times: Vec<f64> = (0..count).map(|i| (i as f64 + 0.5) * duration / count as f64).collect();
    let dir = editor_tmp();
    reader::snapshots(p, &times, w, &|i| dir.join(format!("s{id}_f{:02}.jpg", i + 1)))
        .unwrap_or_default()
        .into_iter()
        .map(|f| f.to_string_lossy().to_string())
        .collect()
}

/// Miniature d'un clip (JPEG 544 px de large).
pub fn thumbnail(p: &Path, out: &Path, at: f64) -> bool {
    com();
    if let Some(d) = out.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    reader::snapshots(p, &[at], 544, &|_| out.to_path_buf()).map(|v| !v.is_empty()).unwrap_or(false)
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
    #[serde(default)]
    pub effects: Effects,
}

/// Passage mis en valeur à l'export : ralenti (speed < 1) et/ou zoom centré sur (cx, cy).
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Passage {
    pub a: f64,
    pub b: f64,
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(default = "one")]
    pub zoom: f64,
    #[serde(default = "half")]
    pub cx: f64,
    #[serde(default = "half")]
    pub cy: f64,
}

fn one() -> f64 {
    1.0
}
fn half() -> f64 {
    0.5
}

/// Effets de l'export : zones floutées (x, y, largeur, hauteur de 0 à 1, puis début et fin en secondes du clip ;
/// sans début ni fin, sur tout le clip) et un passage.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Effects {
    #[serde(default)]
    pub blur: Vec<Vec<f64>>,
    #[serde(default)]
    pub passage: Option<Passage>,
    /// zoom sur son propre passage (sinon celui du ralenti)
    #[serde(default)]
    pub zoom: Option<Passage>,
    /// flou de mouvement sur un passage
    #[serde(default)]
    pub motion: Option<Motion>,
}

/// Flou de mouvement : entre a et b (secondes du clip), chaque image est mêlée aux précédentes.
/// `strength` de 0 (aucun) à 1 (toutes les images des 100 dernières ms à parts égales).
#[derive(Deserialize, Clone, Copy, Debug, Default)]
pub struct Motion {
    pub a: f64,
    pub b: f64,
    #[serde(default = "half")]
    pub strength: f64,
}

impl Motion {
    pub fn on(&self) -> bool {
        self.b > self.a && self.strength > 0.005
    }
    /// le flou prêt pour une vidéo à `fps` images/s
    pub fn blur(&self, fps: f64) -> MotionBlur {
        MotionBlur::new(((0.1 * fps).round() as usize).clamp(2, 8), self.strength.clamp(0.0, 1.0))
    }
}

/// Flou de mouvement : moyenne pondérée des n dernières images ; une image plus ancienne de k images
/// pèse `s^k` (la plus récente compte le plus, la traînée s'estompe ; à s = 1, toutes à parts égales).
pub struct MotionBlur {
    n: usize,
    s: f64,
    ring: std::collections::VecDeque<Vec<u8>>,
    acc: Vec<u32>,
}

impl MotionBlur {
    pub fn new(n: usize, s: f64) -> Self {
        MotionBlur { n: n.clamp(1, 12), s, ring: Default::default(), acc: Vec::new() }
    }
    pub fn reset(&mut self) {
        self.ring.clear();
    }
    pub fn push(&mut self, px: &[u8]) {
        if self.ring.front().is_some_and(|f| f.len() != px.len()) {
            self.ring.clear();
        }
        let mut buf = if self.ring.len() >= self.n { self.ring.pop_front().unwrap() } else { vec![0; px.len()] };
        buf.copy_from_slice(px);
        self.ring.push_back(buf);
    }
    /// écrit l'image floutée dans `out`
    pub fn render(&mut self, out: &mut [u8]) {
        let k = self.ring.len();
        if k < 2 || self.ring[0].len() != out.len() {
            return;
        }
        self.acc.clear();
        self.acc.resize(out.len(), 0);
        let mut total = 0u32;
        for (i, f) in self.ring.iter().enumerate() {
            let w = (1024.0 * self.s.powi((k - 1 - i) as i32)).round() as u32;
            if w == 0 {
                continue;
            }
            total += w;
            for (a, p) in self.acc.iter_mut().zip(f) {
                *a += w * *p as u32;
            }
        }
        for (o, a) in out.iter_mut().zip(&self.acc) {
            *o = ((*a + total / 2) / total) as u8;
        }
    }
}

/// Correspondance temps source → temps de la vidéo exportée (le ralenti allonge son passage).
#[derive(Clone, Copy, Debug)]
pub struct TimeMap {
    a: f64,
    b: f64,
    k: f64,
}

impl TimeMap {
    pub fn new(t_in: f64, t_out: f64, fx: Option<&Effects>) -> Self {
        let dur = (t_out - t_in).max(0.0);
        match fx.and_then(|f| f.passage.as_ref()) {
            Some(p) if p.speed > 0.0 && p.speed < 0.999 => {
                let a = (p.a - t_in).clamp(0.0, dur);
                let b = (p.b - t_in).clamp(a, dur);
                TimeMap { a, b, k: 1.0 / p.speed.clamp(0.1, 1.0) }
            }
            _ => TimeMap { a: 0.0, b: 0.0, k: 1.0 },
        }
    }
    /// temps dans l'export pour un temps `rel` compté depuis le début de la sélection
    pub fn out(&self, rel: f64) -> f64 {
        if rel <= self.a {
            rel
        } else if rel <= self.b {
            self.a + (rel - self.a) * self.k
        } else {
            self.a + (self.b - self.a) * self.k + rel - self.b
        }
    }
    /// l'inverse : quel moment de la source est montré à l'instant `o` de l'export
    fn inv(&self, o: f64) -> f64 {
        let a2 = self.a + (self.b - self.a) * self.k;
        if o <= self.a {
            o
        } else if o <= a2 {
            self.a + (o - self.a) / self.k
        } else {
            o - (self.b - self.a) * (self.k - 1.0)
        }
    }
}

impl ExportSettings {
    /// durée de la vidéo exportée (plus longue avec un ralenti)
    pub fn out_dur(&self) -> f64 {
        TimeMap::new(self.t_in, self.t_out, Some(&self.effects)).out((self.t_out - self.t_in).max(0.0))
    }
}

/// Zoom du passage à l'instant `t` (temps du clip) : partie de l'image gardée, avec un départ et une fin en douceur.
fn crop_at(fx: Option<&Effects>, t: f64) -> Option<[f64; 4]> {
    let f = fx?;
    let p = f.zoom.as_ref().or(f.passage.as_ref())?;
    if p.zoom <= 1.01 || t < p.a || t > p.b {
        return None;
    }
    let ramp = (((t - p.a).min(p.b - t)) / 0.35).clamp(0.0, 1.0);
    let e = ramp * ramp * (3.0 - 2.0 * ramp);
    let z = 1.0 + (p.zoom.min(4.0) - 1.0) * e;
    if z <= 1.005 {
        return None;
    }
    let w = 1.0 / z;
    Some([(p.cx - w / 2.0).clamp(0.0, 1.0 - w), (p.cy - w / 2.0).clamp(0.0, 1.0 - w), w, w])
}

/// Floute des zones d'une image BGRA (trois flous « boîte » de suite ≈ flou gaussien, assez fort pour rendre un texte illisible).
/// Chaque zone a sa force, de 0 (rien) à 1 (texte illisible).
pub fn blur_regions(px: &mut [u8], w: u32, h: u32, stride: u32, shown: (u32, u32), regions: &[([f64; 4], f64)]) {
    let (sw, sh) = (shown.0.min(w) as f64, shown.1.min(h) as f64);
    for (r, force) in regions {
        if *force <= 0.005 {
            continue;
        }
        let x0 = (r[0] * sw).floor().clamp(0.0, sw - 1.0) as usize;
        let y0 = (r[1] * sh).floor().clamp(0.0, sh - 1.0) as usize;
        let x1 = ((r[0] + r[2]) * sw).ceil().clamp(x0 as f64 + 1.0, sw) as usize;
        let y1 = ((r[1] + r[3]) * sh).ceil().clamp(y0 as f64 + 1.0, sh) as usize;
        let (rw, rh) = (x1 - x0, y1 - y0);
        if rw < 2 || rh < 2 {
            continue;
        }
        let rad = (((sw.max(sh) / 90.0).clamp(4.0, 40.0) * force.min(1.0)).round() as usize).min(rw.max(rh) / 2).max(1);
        let st = stride as usize;
        let mut line = vec![0u32; rw.max(rh) * 4];
        for _ in 0..3 {
            // horizontal
            for y in y0..y1 {
                let row = y * st;
                for (i, x) in (x0..x1).enumerate() {
                    for c in 0..4 {
                        line[i * 4 + c] = px[row + x * 4 + c] as u32;
                    }
                }
                box_line(&line[..rw * 4], rw, rad, |i, c, v| px[row + (x0 + i) * 4 + c] = v);
            }
            // vertical
            for x in x0..x1 {
                for (i, y) in (y0..y1).enumerate() {
                    for c in 0..4 {
                        line[i * 4 + c] = px[y * st + x * 4 + c] as u32;
                    }
                }
                box_line(&line[..rh * 4], rh, rad, |i, c, v| px[(y0 + i) * st + x * 4 + c] = v);
            }
        }
    }
}

/// Moyenne glissante sur une ligne de `n` pixels (4 canaux), bords répétés.
fn box_line(src: &[u32], n: usize, rad: usize, mut put: impl FnMut(usize, usize, u8)) {
    let win = (2 * rad + 1) as u32;
    for c in 0..4 {
        let at = |i: isize| src[(i.clamp(0, n as isize - 1) as usize) * 4 + c];
        let mut sum: u32 = (-(rad as isize)..=rad as isize).map(at).sum();
        for i in 0..n {
            put(i, c, (sum / win) as u8);
            sum += at(i as isize + rad as isize + 1);
            sum -= at(i as isize - rad as isize);
        }
    }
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
/// AV1 : même qualité qu'en H.264 avec ~40 % de débit en moins (mesuré : VMAF, clip FiveM 1080p)
const AV1_GAIN: f64 = 0.6;

/// L'encodeur AV1 de la carte graphique est-il disponible ? (vérifié une fois)
pub fn av1_ok() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(VideoEnc::has_av1)
}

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
    let dur = s.out_dur().max(0.1);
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
            let av1 = s.codec == "av1" && av1_ok();
            let bpp_min = if av1 { BPP_MIN * AV1_GAIN } else { BPP_MIN };
            p.codec = if av1 { "av1".into() } else { "h264".into() };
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
                    if v * 1000.0 / (width_for(*h1, sw, sh) as f64 * *h1 as f64 * f1) >= bpp_min {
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
    // encodeurs de Windows : H.264 ; AV1 seulement pour le poids garanti (Discord)
    if !(p.mode == "size" && p.codec == "av1") {
        p.codec = "h264".into();
    }
    p.width = width_for(p.height, sw, sh);
    if p.mode == "size" {
        p.bpp = p.v_kbps * 1000.0 / (p.width as f64 * p.height as f64 * p.fps);
        let av1 = p.codec == "av1";
        let q = quality_word(if av1 { p.bpp / AV1_GAIN } else { p.bpp });
        p.text = format!("{}p · {} i/s · {}{:.1} Mb/s · qualité {q}", p.height, p.fps, if av1 { "AV1 · " } else { "" }, p.v_kbps / 1000.0);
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

/// Un travail en cours (export ou sauvegarde), annulable.
#[derive(Default)]
pub struct Job {
    cancel: std::sync::atomic::AtomicBool,
}

impl Job {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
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

fn progress(app: &AppHandle, pct: f64, stage: &str) {
    let _ = app.emit("job-progress", Progress { pct: pct.clamp(0.0, 100.0) as u32, text: stage.into() });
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

/// Débit vidéo pour une « qualité constante » (cq : plus petit = plus beau).
fn bits_for_cq(w: u32, h: u32, fps: f64, cq: u32) -> u32 {
    let bpp = 0.13 * 0.88f64.powi(cq as i32 - 18);
    ((w as f64 * h as f64 * fps * bpp) as u32).clamp(1_500_000, 120_000_000)
}

/// (largeur, hauteur, i/s) réellement encodés + images H.264 (heures relatives au début).
type Encoded = ((u32, u32, u32), Vec<Packet>);

/// Un morceau à encoder : un clip, sa sélection et ses effets.
pub struct Part<'a> {
    pub src: &'a Path,
    pub info: &'a MediaInfo,
    pub t_in: f64,
    pub t_out: f64,
    pub fx: Option<&'a Effects>,
}

/// Décode la vidéo entre t_in et t_out et la ré-encode par la carte graphique.
#[allow(clippy::too_many_arguments)]
fn encode_video(app: &AppHandle, job: &Job, src: &Path, info: &MediaInfo, t_in: f64, t_out: f64, dims: (u32, u32, f64), bits: u32, sharpen: bool, range: (f64, f64), stage: &str) -> Result<Encoded, String> {
    encode_parts(app, job, &[Part { src, info, t_in, t_out, fx: None }], dims, bits, sharpen, range, stage, false).map(|(d, p, _)| (d, p))
}

/// Encode les morceaux à la suite dans une seule vidéo. Renvoie aussi la durée de chaque morceau dans le résultat.
#[allow(clippy::too_many_arguments)]
fn encode_parts(app: &AppHandle, job: &Job, parts: &[Part], (w, h, fps): (u32, u32, f64), bits: u32, sharpen: bool, (lo, hi): (f64, f64), stage: &str, av1: bool) -> Result<((u32, u32, u32), Vec<Packet>, Vec<f64>), String> {
    let e = |x: windows::core::Error| x.to_string();
    let gpu = Gpu::new().map_err(e)?;
    let fps_i = fps.round().max(1.0) as u32;
    let mut enc = VideoEnc::new_codec(&gpu, w, h, fps_i, "high", Some(bits), 0, av1).map_err(|x| format!("encodeur : {x}"))?;
    enc.wait = true;
    let maps: Vec<TimeMap> = parts.iter().map(|p| TimeMap::new(p.t_in, p.t_out, p.fx)).collect();
    let total: f64 = parts.iter().zip(&maps).map(|(p, m)| m.out((p.t_out - p.t_in).max(0.0))).sum::<f64>().max(0.1);
    let start = now();
    let mut out = Vec::new();
    let mut last_slot = -1i64;
    let mut done = 0.0;
    let mut lens = Vec::new();
    let mut n = 0u32;
    for (part, map) in parts.iter().zip(&maps) {
        let info = part.info;
        let blur: Vec<([f64; 4], f64, f64, f64)> = part
            .fx
            .map(|f| {
                f.blur
                    .iter()
                    .filter(|b| b.len() >= 4)
                    .map(|b| ([b[0], b[1], b[2], b[3]], b.get(4).copied().unwrap_or(f64::MIN), b.get(5).copied().unwrap_or(f64::MAX), b.get(6).copied().unwrap_or(1.0)))
                    .collect()
            })
            .unwrap_or_default();
        let motion = part.fx.and_then(|f| f.motion).filter(|m| m.on());
        let mut mb = motion.map(|m| m.blur(info.fps.max(1.0)));
        let base = last_slot + 1;
        enc.input_bt601(info.bt601);
        // décodage par la carte graphique si possible (pas avec les flous : ils se font sur les pixels)
        let gpu_dec = if blur.is_empty() && motion.is_none() { Reader::open_gpu(part.src, &gpu.dev).ok() } else { None };
        let r = match gpu_dec {
            Some(r) => r,
            None => {
                let r = Reader::open(part.src, true).map_err(|x| format!("lecture du clip : {x}"))?;
                let st = r.video.ok_or("Pas de vidéo dans ce fichier")?;
                r.only(st).map_err(e)?;
                r.want_rgb(st).map_err(|x| format!("décodage vidéo impossible (format non pris en charge par Windows) : {x}"))?;
                r
            }
        };
        let on_gpu = r.is_gpu();
        let st = r.video.ok_or("Pas de vidéo dans ce fichier")?;
        let size = r.frame_size(st).map_err(e)?;
        // taille réelle de l'image (le décodeur arrondit souvent 1080 → 1088 lignes)
        let shown = (size.0.min(info.width.max(2)), size.1.min(info.height.max(2)));
        enc.for_source(shown.0, shown.1).map_err(e)?;
        enc.sharpen(sharpen);
        if part.t_in > 0.0 {
            r.seek(part.t_in).map_err(e)?;
        }
        let tex = gpu.texture(size.0, size.1, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, false).map_err(e)?;
        let half = 0.5 / info.fps.max(1.0);
        let dur = (part.t_out - part.t_in).max(0.1);
        loop {
            if job.cancelled() {
                return Err("annulé".into());
            }
            // une image : soit une texture du décodeur, soit des pixels à envoyer à la carte
            let (ft, gpu_frame, cpu_frame) = if on_gpu {
                match r.next_gpu(st).map_err(e)? {
                    Some((t, tx, idx, keep)) => (t, Some((tx, idx, keep)), None),
                    None => break,
                }
            } else {
                match r.next_frame(st, size).map_err(e)? {
                    Some(f) => (f.t, None, Some(f)),
                    None => break,
                }
            };
            if ft < part.t_in - half {
                continue; // la recherche repart de l'image clé précédente
            }
            if ft >= part.t_out - half {
                break;
            }
            // flou de mouvement : chaque image de la source compte, même celles qui ne sont pas gardées
            let mo_on = motion.is_some_and(|m| ft >= m.a && ft < m.b);
            if let (Some(mb), Some(f)) = (mb.as_mut(), cpu_frame.as_ref()) {
                if mo_on {
                    mb.push(&f.bgra);
                } else {
                    mb.reset();
                }
            }
            let rel = (ft - part.t_in).max(0.0);
            let slot = base + (map.out(rel) * fps).round() as i64;
            if slot <= last_slot {
                continue; // moins d'images par seconde que la source
            }
            // ralenti : la même image est répétée pour garder la fluidité
            let first = (last_slot + 1).max(slot - 16);
            enc.crop = crop_at(part.fx, ft);
            if let Some(mut f) = cpu_frame {
                if let (true, Some(mb)) = (mo_on, mb.as_mut()) {
                    mb.render(&mut f.bgra);
                }
                let now: Vec<([f64; 4], f64)> = blur.iter().filter(|(_, a, b, _)| ft >= *a && ft < *b).map(|(r, _, _, s)| (*r, *s)).collect();
                if !now.is_empty() {
                    blur_regions(&mut f.bgra, f.w, f.h, f.w * 4, shown, &now);
                }
                unsafe {
                    gpu.ctx.UpdateSubresource(&tex, 0, None, f.bgra.as_ptr() as _, f.w * 4, 0);
                }
                for sl in first..=slot {
                    enc.encode(&tex, f.w, f.h, start + sl as f64 / fps, &mut out).map_err(|x| format!("encodage : {x}"))?;
                }
            } else if let Some((tx, idx, _keep)) = gpu_frame {
                for sl in first..=slot {
                    enc.encode_slice(&tx, idx, shown.0, shown.1, start + sl as f64 / fps, &mut out).map_err(|x| format!("encodage : {x}"))?;
                }
            }
            last_slot = slot;
            n += 1;
            if n % 15 == 0 {
                progress(app, lo + (hi - lo) * (done + map.out(rel)) / total, stage);
            }
        }
        done += map.out(dur);
        lens.push((last_slot + 1 - base).max(0) as f64 / fps);
    }
    enc.finish(&mut out).map_err(|x| format!("encodage : {x}"))?;
    for p in out.iter_mut() {
        p.t -= start;
    }
    if out.is_empty() {
        return Err("Aucune image encodée".into());
    }
    Ok(((enc.w, enc.h, enc.fps), out, lens))
}

/// Image BMP 24 bits (lue par Real-ESRGAN) depuis des pixels BGRA. `stride` : octets par ligne de la source.
fn write_bmp(path: &Path, bgra: &[u8], stride: usize, w: u32, h: u32) -> Result<(), String> {
    let row = (w as usize * 3).div_ceil(4) * 4;
    let size = 54 + row * h as usize;
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(size as u32).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes()); // de bas en haut
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&[0; 24]);
    for y in (0..h as usize).rev() {
        let line = &bgra[y * stride..y * stride + w as usize * 4];
        for px in line.chunks_exact(4) {
            b.extend_from_slice(&px[..3]);
        }
        b.resize(b.len() + row - w as usize * 3, 0);
    }
    std::fs::write(path, b).map_err(|e| format!("image temporaire : {e}"))
}

/// Lance Real-ESRGAN sur un paquet d'images. `tick(n)` : nombre d'images déjà faites dans le paquet.
fn run_esrgan(exe: &Path, din: &Path, dout: &Path, log: &Path, job: &Job, n: usize, tick: &mut dyn FnMut(usize)) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // chemins « \\?\C:\… » : Real-ESRGAN ne les reconnaît pas comme absolus
    let plain = |p: &Path| PathBuf::from(p.to_string_lossy().strip_prefix(r"\\?\").map(String::from).unwrap_or_else(|| p.to_string_lossy().to_string()));
    let (exe, din, dout) = (&plain(exe), &plain(din), &plain(dout));
    let models = exe.parent().unwrap().join("models");
    let err = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let mut child = std::process::Command::new(exe)
        .args(["-i"]).arg(din).args(["-o"]).arg(dout)
        .args(["-n", "realesr-animevideov3-x2", "-s", "2", "-f", "png", "-m"]).arg(&models)
        .stdout(std::process::Stdio::null())
        .stderr(err)
        .creation_flags(0x0800_0000) // pas de fenêtre
        .spawn()
        .map_err(|e| format!("amélioration IA : {e}"))?;
    let count = || std::fs::read_dir(dout).map(|d| d.flatten().filter(|f| f.path().extension().is_some_and(|x| x == "png")).count()).unwrap_or(0);
    loop {
        if job.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("annulé".into());
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            let got = count();
            if st.success() && got >= n {
                tick(got);
                return Ok(());
            }
            let msg = std::fs::read_to_string(log).unwrap_or_default();
            let last = msg.lines().rev().find(|l| !l.trim().is_empty() && !l.trim_end().ends_with('%')).unwrap_or("").trim().to_string();
            return Err(format!("L'amélioration IA n'a pas pu tourner sur ta carte graphique (pilote Vulkan à jour ?). {last}"));
        }
        tick(count());
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[derive(Serialize, Clone)]
struct Eta {
    secs: u32,
}

/// Amélioration IA (Real-ESRGAN, modèle vidéo rapide) : chaque image est agrandie ×2 par l'IA, puis réencodée
/// (jusqu'à 3840 × 2160). Le résultat rejoint la bibliothèque à côté de l'original, relié à lui pour la comparaison.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
pub fn ai_enhance(app: &AppHandle, job: &Job, src: &Path, info: &MediaInfo, t_in: f64, t_out: f64, volumes: &[f64], motion: Option<Motion>, tool: &Path, root: &Path) -> Result<String, String> {
    com();
    let exe = tool.join("realesrgan-ncnn-vulkan.exe");
    if !exe.exists() {
        return Err("Le module d'amélioration IA est introuvable : réinstalle FlashRec.".into());
    }
    let (t_in, t_out) = (t_in.max(0.0), t_out.min(info.duration.max(t_in)));
    if t_out - t_in < 0.3 {
        return Err("Sélection vide".into());
    }
    if info.height > 1440 {
        return Err("Ce clip est déjà en très haute définition : l'amélioration IA sert aux clips jusqu'à 1440p.".into());
    }
    let e = |x: windows::core::Error| x.to_string();
    let work = temp_dir().join(format!("ia-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let (din, dout) = (work.join("in"), work.join("out"));
    std::fs::create_dir_all(&din).and_then(|_| std::fs::create_dir_all(&dout)).map_err(|x| x.to_string())?;
    struct Clean(PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _clean = Clean(work.clone());

    progress(app, 0.0, "Préparation du son…");
    let audio = match mixed_audio(src, volumes, info.tracks.len(), t_in, t_out)? {
        Some(pcm) => {
            let kb = aenc::kbps(192);
            vec![mp4::Audio { title: "Son".into(), frames: aenc::encode_at(&pcm, kb).map_err(|e| format!("son : {e}"))?, kbps: kb }]
        }
        None => Vec::new(),
    };

    let r = Reader::open(src, true).map_err(|x| format!("lecture du clip : {x}"))?;
    let st = r.video.ok_or("Pas de vidéo dans ce fichier")?;
    r.only(st).map_err(e)?;
    r.want_rgb(st).map_err(|x| format!("décodage vidéo impossible (format non pris en charge par Windows) : {x}"))?;
    let size = r.frame_size(st).map_err(e)?;
    let shown = (size.0.min(info.width.max(2)), size.1.min(info.height.max(2)));
    let (w2, h2) = (shown.0 * 2, shown.1 * 2);
    let k = (3840.0 / w2 as f64).min(2160.0 / h2 as f64).min(1.0);
    let (ow, oh) = (((w2 as f64 * k) as u32) & !1, ((h2 as f64 * k) as u32) & !1);
    let fps = info.fps.max(1.0);
    let gpu = Gpu::new().map_err(e)?;
    let mut enc = VideoEnc::new_codec(&gpu, ow, oh, fps.round() as u32, "high", Some(bits_for_cq(ow, oh, fps, 16)), 0, false).map_err(|x| format!("encodeur : {x}"))?;
    enc.wait = true;
    enc.for_source(w2, h2).map_err(e)?;
    let tex = gpu.texture(w2, h2, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, false).map_err(e)?;
    if t_in > 0.0 {
        r.seek(t_in).map_err(e)?;
    }
    let half = 0.5 / fps;
    let total = ((t_out - t_in) * fps).max(1.0);
    // flou de mouvement après l'agrandissement (l'IA travaille sur des images nettes)
    let motion = motion.filter(|m| m.on());
    let mut mb = motion.map(|m| m.blur(fps));
    let start = now();
    let clock = std::time::Instant::now();
    let (mut out, mut last_slot, mut done, mut idx, mut ended) = (Vec::new(), -1i64, 0usize, 0u64, false);
    let mut batch: Vec<(String, i64, i64, f64)> = Vec::new();
    let log = work.join("ia.log");
    progress(app, 1.0, "Amélioration IA…");
    while !ended {
        // 1. un paquet d'images de la vidéo
        while batch.len() < 24 {
            if job.cancelled() {
                return Err("annulé".into());
            }
            let Some(f) = r.next_frame(st, size).map_err(e)? else {
                ended = true;
                break;
            };
            if f.t < t_in - half {
                continue;
            }
            if f.t >= t_out - half {
                ended = true;
                break;
            }
            let slot = ((f.t - t_in).max(0.0) * fps).round() as i64;
            if slot <= last_slot {
                continue;
            }
            let first = (last_slot + 1).max(slot - 16);
            last_slot = slot;
            idx += 1;
            let name = format!("{idx:07}");
            write_bmp(&din.join(format!("{name}.bmp")), &f.bgra, f.w as usize * 4, shown.0, shown.1)?;
            batch.push((name, first, slot, f.t));
        }
        if batch.is_empty() {
            break;
        }
        // 2. l'IA agrandit le paquet
        let base = done;
        run_esrgan(&exe, &din, &dout, &log, job, batch.len(), &mut |n| {
            let d = (base + n) as f64;
            progress(app, 1.0 + 96.0 * (d / total).min(1.0), "Amélioration IA…");
            if d >= 4.0 {
                let left = clock.elapsed().as_secs_f64() / d * (total - d).max(0.0);
                let _ = app.emit("job-eta", Eta { secs: left.round() as u32 });
            }
        })?;
        // 3. encodage des images agrandies
        for (name, first, slot, ft) in batch.drain(..) {
            let p = dout.join(format!("{name}.png"));
            let (mut px, w, h) = crate::native::image::load_bgra(&p).map_err(|x| format!("image IA : {x}"))?;
            if (w, h) != (w2, h2) {
                return Err(format!("image IA de taille inattendue ({w} × {h})"));
            }
            if let Some(mb) = mb.as_mut() {
                if motion.is_some_and(|m| ft >= m.a && ft < m.b) {
                    mb.push(&px);
                    mb.render(&mut px);
                } else {
                    mb.reset();
                }
            }
            unsafe {
                gpu.ctx.UpdateSubresource(&tex, 0, None, px.as_ptr() as _, w * 4, 0);
            }
            for sl in first..=slot {
                enc.encode(&tex, w2, h2, start + sl as f64 / fps, &mut out).map_err(|x| format!("encodage : {x}"))?;
            }
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(din.join(format!("{name}.bmp")));
            done += 1;
        }
    }
    enc.finish(&mut out).map_err(|x| format!("encodage : {x}"))?;
    for p in out.iter_mut() {
        p.t -= start;
    }
    if out.is_empty() {
        return Err("Aucune image encodée".into());
    }
    progress(app, 98.0, "Enregistrement…");
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let dst = unique(src.with_file_name(format!("{stem} (IA).mp4")));
    write_mp4(&dst, (enc.w, enc.h, enc.fps), &out, (&[], &[]), &audio)?;
    clip_index_set(&dst, t_out - t_in, &["Son".to_string()]);
    library::link_ai(&dst, src, t_in, root);
    progress(app, 100.0, "Terminé");
    Ok(dst.to_string_lossy().to_string())
}

/// Son au rythme de la vidéo exportée : le passage ralenti est étiré (le son devient plus grave, effet ralenti).
fn retime(pcm: Vec<i16>, map: &TimeMap, dur: f64) -> Vec<i16> {
    if (map.k - 1.0).abs() < 1e-6 {
        return pcm;
    }
    let frames_in = pcm.len() / 2;
    let n = (map.out(dur) * 48_000.0) as usize;
    let mut out = Vec::with_capacity(n * 2);
    for j in 0..n {
        let f = map.inv(j as f64 / 48_000.0) * 48_000.0;
        let i = f.floor() as usize;
        let t = (f - i as f64) as f32;
        for c in 0..2 {
            let a = pcm.get((i.min(frames_in.saturating_sub(1))) * 2 + c).copied().unwrap_or(0) as f32;
            let b = pcm.get(((i + 1).min(frames_in.saturating_sub(1))) * 2 + c).copied().unwrap_or(0) as f32;
            out.push((a + (b - a) * t) as i16);
        }
    }
    out
}

fn write_mp4(path: &Path, (w, h, fps): (u32, u32, u32), packets: &[Packet], params: (&[u8], &[u8]), audio: &[mp4::Audio]) -> Result<(), String> {
    write_mp4_as(path, (w, h, fps), packets, params, audio, false)
}

fn write_mp4_as(path: &Path, (w, h, fps): (u32, u32, u32), packets: &[Packet], params: (&[u8], &[u8]), audio: &[mp4::Audio], av1: bool) -> Result<(), String> {
    let refs: Vec<(f64, &[u8])> = packets.iter().map(|p| (p.t, p.data.as_slice())).collect();
    let v = if av1 { mp4::Video::from_av1_packets(w, h, fps, &refs) } else { mp4::Video::from_packets(w, h, fps, &refs, params) };
    if v.sps.is_empty() {
        return Err("En-têtes vidéo manquants".into());
    }
    mp4::write(path, &v, audio).map_err(|e| format!("écriture : {e}"))
}

/// Limiteur doux : évite la saturation quand on monte le son ou qu'on mélange des pistes.
fn soft_limit(x: f32) -> f32 {
    let t = 0.9f32;
    let a = x.abs();
    if a <= t { x } else { x.signum() * (t + (1.0 - t) * ((a - t) / (1.0 - t)).tanh()) }
}

/// Mélange les pistes (volume par piste) entre t_in et t_out.
fn mixed_audio(src: &Path, volumes: &[f64], n_tracks: usize, t_in: f64, t_out: f64) -> Result<Option<Vec<i16>>, String> {
    let used: Vec<(usize, f64)> = volumes.iter().copied().enumerate().take(n_tracks).filter(|(_, v)| *v > 0.001).collect();
    if used.is_empty() {
        return Ok(None);
    }
    let boost = used.len() >= 2 || used.iter().any(|(_, v)| *v > 1.0);
    let len = ((t_out - t_in).max(0.0) * 48_000.0) as usize * 2;
    let mut mix = vec![0f32; len];
    for (i, v) in used {
        let pcm = reader::audio_track(src, i, t_in, Some(t_out)).map_err(|e| format!("son : {e}"))?;
        for (m, s) in mix.iter_mut().zip(pcm.iter()) {
            *m += *s as f32 / 32768.0 * v as f32;
        }
    }
    Ok(Some(mix.into_iter().map(|x| ((if boost { soft_limit(x) } else { x.clamp(-1.0, 1.0) }) * 32767.0) as i16).collect()))
}

pub fn export(app: &AppHandle, job: &Job, src: &Path, info: &MediaInfo, s: &ExportSettings, exports_dir: &Path) -> Result<String, String> {
    com();
    let p = plan(s, info);
    let suffix = match s.preset.as_str() {
        "discord" => "discord",
        "hq" => "HQ",
        "max" => "MAX",
        _ => "perso",
    };
    std::fs::create_dir_all(exports_dir).map_err(|e| e.to_string())?;
    let out = unique(exports_dir.join(format!("{}_{suffix}.mp4", src.file_stem().unwrap().to_string_lossy())));
    let end = if info.duration > 0.0 { info.duration } else { s.t_out };
    let (t_in, t_out) = (s.t_in.clamp(0.0, end), s.t_out.min(end));
    if t_out - t_in < 0.05 {
        return Err("Sélection vide".into());
    }
    let up = p.height > info.height;

    progress(app, 1.0, "Préparation du son…");
    let fx = Some(&s.effects);
    let map = TimeMap::new(t_in, t_out, fx);
    let audio = match mixed_audio(src, &s.volumes, info.tracks.len(), t_in, t_out)?.map(|p| retime(p, &map, t_out - t_in)) {
        Some(pcm) => {
            let kb = aenc::kbps(p.a_kbps);
            vec![mp4::Audio { title: "Son".into(), frames: aenc::encode_at(&pcm, kb).map_err(|e| format!("son : {e}"))?, kbps: kb }]
        }
        None => Vec::new(),
    };
    let audio_bytes: u64 = audio.iter().flat_map(|a| a.frames.iter()).map(|f| f.len() as u64).sum();

    let res = (|| -> Result<(), String> {
        if p.mode == "quality" {
            let bits = bits_for_cq(p.width, p.height, p.fps, p.cq);
            let part = [Part { src, info, t_in, t_out, fx }];
            let (dims, pk, _) = encode_parts(app, job, &part, (p.width, p.height, p.fps), bits, s.sharpen || up, (3.0, 98.0), "Encodage…", false)?;
            write_mp4(&out, dims, &pk, (&[], &[]), &audio)
        } else {
            // poids garanti : on vise le débit calculé, et on resserre si le fichier dépasse
            let video_budget = (p.limit - audio_bytes as f64).max(p.limit * 0.3);
            let mut v = video_budget * 8.0 / p.dur * 0.97;
            let mut last = String::new();
            for attempt in 0..3 {
                let stage = if attempt == 0 { "Compression…" } else { "Ajustement du poids…" };
                let lo = 3.0 + attempt as f64 * 10.0;
                let part = [Part { src, info, t_in, t_out, fx }];
                let av1 = p.codec == "av1";
                let (dims, pk, _) = encode_parts(app, job, &part, (p.width, p.height, p.fps), v as u32, s.sharpen || up, (lo, 98.0), stage, av1)?;
                write_mp4_as(&out, dims, &pk, (&[], &[]), &audio, av1)?;
                let size = out.metadata().map(|m| m.len() as f64).unwrap_or(0.0);
                if size <= p.limit * 0.995 {
                    return Ok(());
                }
                last = format!("{:.1} Mo", size / 1e6);
                v *= 0.92 * p.limit / size;
            }
            Err(format!("Impossible de tenir le poids demandé ({last}) : raccourcis le clip."))
        }
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&out);
        return Err(e);
    }
    progress(app, 100.0, "Terminé");
    Ok(out.to_string_lossy().to_string())
}

/// Annexe B (codes de départ) : ce que les lecteurs de Windows donnent parfois en « longueur + NAL ».
fn to_annexb(d: &[u8]) -> Vec<u8> {
    if d.starts_with(&[0, 0, 0, 1]) || d.starts_with(&[0, 0, 1]) {
        return d.to_vec();
    }
    let mut out = Vec::with_capacity(d.len() + 16);
    let mut i = 0;
    while i + 4 <= d.len() {
        let n = u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]) as usize;
        i += 4;
        if i + n > d.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&d[i..i + n]);
        i += n;
    }
    out
}

/// Vidéo copiée telle quelle (aucune perte) : images compressées lues dans le fichier.
fn copy_video(src: &Path) -> Result<(Vec<Packet>, (Vec<u8>, Vec<u8>)), String> {
    let e = |x: windows::core::Error| x.to_string();
    let r = Reader::open(src, false).map_err(e)?;
    let st = r.video.ok_or("Pas de vidéo dans ce fichier")?;
    r.only(st).map_err(e)?;
    let (mut sps, mut pps) = (Vec::new(), Vec::new());
    let hdr = to_annexb(&r.sequence_header(st));
    for n in mp4::nals(&hdr) {
        match n[0] & 0x1f {
            7 => sps = n.to_vec(),
            8 => pps = n.to_vec(),
            _ => {}
        }
    }
    let mut out = Vec::new();
    while let Some((t, s)) = r.next(st).map_err(e)? {
        let d = to_annexb(&crate::native::venc::sample_bytes(&s).map_err(e)?);
        let key = mp4::is_keyframe(&d);
        out.push(Packet { t, key, data: d });
    }
    Ok((out, (sps, pps)))
}

#[derive(Deserialize, Clone, Debug)]
pub struct SaveTrack {
    pub index: usize,
    pub name: String,
    pub volume: f64,
}

/// Sauvegarde la découpe + le son de chaque piste dans le clip (remplacer) ou à côté (copie).
/// Vidéo copiée telle quelle si pas de découpe ; sinon ré-encodée (coupe à l'image près).
#[allow(clippy::too_many_arguments)]
pub fn save_edit(app: &AppHandle, job: &Job, src: &Path, info: &MediaInfo, t_in: f64, t_out: f64, tracks: &[SaveTrack], replace: bool, quality: &str, root: &Path) -> Result<String, String> {
    com();
    let trimmed = t_in > 0.05 || t_out < info.duration - 0.05;
    let (t0, t1) = if trimmed { (t_in.max(0.0), t_out.min(info.duration)) } else { (0.0, info.duration) };
    let tmp = temp_dir().join(format!("edit_{}.mp4", chrono::Local::now().timestamp_millis()));

    // son : chaque piste gardée, avec son volume
    let mut keep: Vec<SaveTrack> = tracks.iter().filter(|t| t.volume > 0.001).cloned().collect();
    if keep.is_empty() && !tracks.is_empty() {
        keep.push(SaveTrack { index: tracks[0].index, name: "Muet".into(), volume: 0.0 });
    }
    let mut audio = Vec::new();
    for (k, t) in keep.iter().enumerate() {
        if job.cancelled() {
            return Err("annulé".into());
        }
        progress(app, 2.0 + 18.0 * k as f64 / keep.len() as f64, "Son…");
        let mut pcm = reader::audio_track(src, t.index, t0, Some(t1)).map_err(|e| format!("son : {e}"))?;
        if (t.volume - 1.0).abs() > 0.001 {
            let v = t.volume as f32;
            for x in pcm.iter_mut() {
                *x = (soft_limit(*x as f32 / 32768.0 * v) * 32767.0) as i16;
            }
        }
        audio.push(mp4::Audio { title: t.name.clone(), frames: aenc::encode(&pcm).map_err(|e| format!("son : {e}"))?, kbps: 192 });
    }

    let r = if trimmed || !info.h264 {
        let q = crate::recorder::quality_q(quality).saturating_sub(2).max(12);
        let fps = info.fps.round().max(1.0);
        let bits = bits_for_cq(info.width, info.height, fps, q);
        encode_video(app, job, src, info, t0, t1, (info.width, info.height, fps), bits, false, (20.0, 98.0), "Sauvegarde du clip…")
            .and_then(|(dims, pk)| write_mp4(&tmp, dims, &pk, (&[], &[]), &audio))
    } else {
        progress(app, 40.0, "Sauvegarde du clip…");
        copy_video(src).and_then(|(pk, params)| {
            write_mp4(&tmp, (info.width, info.height, info.fps.round().max(1.0) as u32), &pk, (&params.0, &params.1), &audio)
        })
    };
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }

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
        match put_file(&tmp, &target) {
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
    if let Ok(ni) = media_info(&target) {
        clip_index_set(&target, ni.duration, &ni.tracks);
    }
    progress(app, 100.0, "Terminé");
    Ok(target.to_string_lossy().to_string())
}

/// Assemble plusieurs clips à la suite dans un nouveau clip (« Montage_… »), son compris.
pub fn montage(app: &AppHandle, job: &Job, paths: &[PathBuf], quality: &str, root: &Path) -> Result<String, String> {
    com();
    if paths.len() < 2 {
        return Err("Choisis au moins deux clips.".into());
    }
    // un montage (recette) donne son passage, ses volumes et ses effets
    let pieces: Vec<Piece> = paths
        .iter()
        .map(|p| {
            if library::is_recipe(p) {
                let r = library::read_recipe(p).ok_or_else(|| format!("{} : montage illisible", p.file_name().unwrap_or_default().to_string_lossy()))?;
                let fx = if r.effects.is_null() { Effects::default() } else { serde_json::from_value(r.effects.clone()).unwrap_or_default() };
                Ok(Piece { src: library::recipe_source(&r, root), t_in: r.t_in, t_out: r.t_out, volumes: r.volumes.clone(), fx })
            } else {
                Ok(Piece { src: p.clone(), t_in: 0.0, t_out: f64::MAX, volumes: Vec::new(), fx: Effects::default() })
            }
        })
        .collect::<Result<_, String>>()?;
    let infos: Vec<MediaInfo> = pieces.iter().map(|p| media_info(&p.src).map_err(|e| format!("{} : {e}", p.src.file_name().unwrap_or_default().to_string_lossy()))).collect::<Result<_, _>>()?;
    let first = &infos[0];
    let fps = first.fps.round().max(1.0);
    let q = crate::recorder::quality_q(quality).saturating_sub(2).max(12);
    let bits = bits_for_cq(first.width, first.height, fps, q);
    let parts: Vec<Part> = pieces.iter().zip(&infos).map(|(p, i)| Part { src: &p.src, info: i, t_in: p.t_in, t_out: p.t_out.min(i.duration), fx: Some(&p.fx) }).collect();
    let (dims, pk, lens) = encode_parts(app, job, &parts, (first.width, first.height, fps), bits, false, (2.0, 90.0), "Assemblage…", false)?;
    progress(app, 92.0, "Son…");
    let mut pcm: Vec<i16> = Vec::new();
    for ((p, i), len) in pieces.iter().zip(&infos).zip(&lens) {
        let n = (len * 48_000.0).round() as usize * 2;
        let mut vols = p.volumes.clone();
        vols.resize(i.tracks.len(), 1.0);
        let t_out = p.t_out.min(i.duration);
        let map = TimeMap::new(p.t_in, t_out, Some(&p.fx));
        let mut a = mixed_audio(&p.src, &vols, i.tracks.len(), p.t_in, t_out)?.map(|x| retime(x, &map, t_out - p.t_in)).unwrap_or_default();
        a.resize(n, 0);
        pcm.extend(a);
    }
    let audio = vec![mp4::Audio { title: "Son".into(), frames: aenc::encode(&pcm).map_err(|e| format!("son : {e}"))?, kbps: 192 }];
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
    let out = unique(root.join(format!("Montage_{stamp}.mp4")));
    write_mp4(&out, dims, &pk, (&[], &[]), &audio)?;
    clip_index_set(&out, lens.iter().sum(), &["Son".to_string()]);
    progress(app, 100.0, "Terminé");
    Ok(out.to_string_lossy().to_string())
}

/// Vidéo de qualité « haute » d'un passage, avec volumes et effets, écrite dans `out_dir`. Renvoie son chemin.
#[allow(clippy::too_many_arguments)]
pub fn render_hq(app: &AppHandle, job: &Job, src: &Path, t_in: f64, t_out: f64, volumes: &[f64], effects: &serde_json::Value, out_dir: &Path) -> Result<PathBuf, String> {
    let info = media_info(src)?;
    let mut vols = volumes.to_vec();
    vols.resize(info.tracks.len(), 1.0);
    let s = ExportSettings {
        preset: "hq".into(),
        t_in,
        t_out,
        volumes: vols,
        target_mb: 0.0,
        height: None,
        fps: None,
        priority: "sharp".into(),
        sharpen: false,
        codec: "h264".into(),
        cq: 18,
        effects: if effects.is_null() { Effects::default() } else { serde_json::from_value(effects.clone()).unwrap_or_default() },
    };
    export(app, job, src, &info, &s, out_dir).map(PathBuf::from)
}

/// Transforme un montage (recette) en vraie vidéo, à sa place. Renvoie le chemin de la vidéo.
pub fn bake_recipe(app: &AppHandle, job: &Job, recipe: &Path, root: &Path) -> Result<String, String> {
    com();
    let r = library::read_recipe(recipe).ok_or("Montage illisible")?;
    let src = library::recipe_source(&r, root);
    let tmp = temp_dir().join(format!("bake_{}", chrono::Local::now().timestamp_millis()));
    let made = render_hq(app, job, &src, r.t_in, r.t_out, &r.volumes, &r.effects, &tmp)?;
    let out = unique(recipe.with_extension("mp4"));
    std::fs::rename(&made, &out).or_else(|_| std::fs::copy(&made, &out).map(|_| ())).map_err(|e| format!("écriture : {e}"))?;
    let _ = std::fs::remove_dir_all(&tmp);
    clip_index_set(&out, library::recipe_duration(&r), &["Son".to_string()]);
    let _ = std::fs::remove_file(recipe);
    let _ = std::fs::remove_file(library::thumb_file(recipe, root));
    Ok(out.to_string_lossy().to_string())
}

/// Remplace l'original par la version coupée avec ses effets (flou, ralenti, zoom).
pub fn replace_with_effects(app: &AppHandle, job: &Job, src: &Path, t_in: f64, t_out: f64, volumes: &[f64], effects: &serde_json::Value, root: &Path) -> Result<String, String> {
    com();
    let tmp = temp_dir().join(format!("fx_{}", chrono::Local::now().timestamp_millis()));
    let made = render_hq(app, job, src, t_in, t_out, volumes, effects, &tmp)?;
    let dur = media_info(&made).map(|i| i.duration).unwrap_or(t_out - t_in);
    let mut last = String::new();
    for _ in 0..20 {
        match put_file(&made, src) {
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
    let _ = std::fs::remove_dir_all(&tmp);
    if !last.is_empty() {
        return Err(format!("Impossible d'écrire le clip : {last}"));
    }
    let _ = std::fs::remove_file(library::thumb_file(src, root));
    clip_index_set(src, dur, &["Son".to_string()]);
    Ok(src.to_string_lossy().to_string())
}

/// Met `from` à la place de `to`. Toujours un nouveau fichier : si `to` a un second nom (copie dans un dossier,
/// sans place en plus), l'autre nom garde l'ancienne vidéo au lieu d'être modifié lui aussi.
fn put_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // autre disque : copie à côté, puis échange
    let part = to.with_extension("mp4.part");
    std::fs::copy(from, &part)?;
    std::fs::rename(&part, to).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

/// Un morceau d'assemblage : un clip entier, ou le passage gardé d'un montage (recette).
struct Piece {
    src: PathBuf,
    t_in: f64,
    t_out: f64,
    volumes: Vec<f64>,
    fx: Effects,
}

pub type SharedJob = Arc<Mutex<Option<Arc<Job>>>>;
