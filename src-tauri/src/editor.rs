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
    p.codec = "h264".into(); // encodeurs de Windows : H.264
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

/// Décode la vidéo entre t_in et t_out et la ré-encode par la carte graphique.
#[allow(clippy::too_many_arguments)]
fn encode_video(app: &AppHandle, job: &Job, src: &Path, info: &MediaInfo, t_in: f64, t_out: f64, (w, h, fps): (u32, u32, f64), bits: u32, sharpen: bool, (lo, hi): (f64, f64), stage: &str) -> Result<Encoded, String> {
    let e = |x: windows::core::Error| x.to_string();
    let gpu = Gpu::new().map_err(e)?;
    let fps_i = fps.round().max(1.0) as u32;
    let mut enc = VideoEnc::new_with(&gpu, w, h, fps_i, "high", Some(bits), 0).map_err(|x| format!("encodeur : {x}"))?;
    enc.wait = true;
    enc.input_bt601(info.bt601);
    // décodage par la carte graphique si possible, sinon par le processeur
    let gpu_dec = Reader::open_gpu(src, &gpu.dev).ok();
    let r = match gpu_dec {
        Some(r) => r,
        None => {
            let r = Reader::open(src, true).map_err(|x| format!("lecture du clip : {x}"))?;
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
    if t_in > 0.0 {
        r.seek(t_in).map_err(e)?;
    }
    let tex = gpu.texture(size.0, size.1, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, false).map_err(e)?;
    let start = now();
    let half = 0.5 / info.fps.max(1.0);
    let dur = (t_out - t_in).max(0.1);
    let mut last_slot = -1i64;
    let mut out = Vec::new();
    let mut n = 0u32;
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
        if ft < t_in - half {
            continue; // la recherche repart de l'image clé précédente
        }
        if ft >= t_out - half {
            break;
        }
        let rel = (ft - t_in).max(0.0);
        let slot = (rel * fps).round() as i64;
        if slot <= last_slot {
            continue; // moins d'images par seconde que la source
        }
        last_slot = slot;
        let at = start + slot as f64 / fps;
        if let Some((tx, idx, _keep)) = gpu_frame {
            enc.encode_slice(&tx, idx, shown.0, shown.1, at, &mut out).map_err(|x| format!("encodage : {x}"))?;
        } else if let Some(f) = cpu_frame {
            unsafe {
                gpu.ctx.UpdateSubresource(&tex, 0, None, f.bgra.as_ptr() as _, f.w * 4, 0);
            }
            enc.encode(&tex, f.w, f.h, at, &mut out).map_err(|x| format!("encodage : {x}"))?;
        }
        n += 1;
        if n % 15 == 0 {
            progress(app, lo + (hi - lo) * rel / dur, stage);
        }
    }
    enc.finish(&mut out).map_err(|x| format!("encodage : {x}"))?;
    for p in out.iter_mut() {
        p.t -= start;
    }
    if out.is_empty() {
        return Err("Aucune image encodée".into());
    }
    Ok(((enc.w, enc.h, enc.fps), out))
}

fn write_mp4(path: &Path, (w, h, fps): (u32, u32, u32), packets: &[Packet], params: (&[u8], &[u8]), audio: &[mp4::Audio]) -> Result<(), String> {
    let refs: Vec<(f64, &[u8])> = packets.iter().map(|p| (p.t, p.data.as_slice())).collect();
    let v = mp4::Video::from_packets(w, h, fps, &refs, params);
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
    let audio = match mixed_audio(src, &s.volumes, info.tracks.len(), t_in, t_out)? {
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
            let (dims, pk) = encode_video(app, job, src, info, t_in, t_out, (p.width, p.height, p.fps), bits, s.sharpen || up, (3.0, 98.0), "Encodage…")?;
            write_mp4(&out, dims, &pk, (&[], &[]), &audio)
        } else {
            // poids garanti : on vise le débit calculé, et on resserre si le fichier dépasse
            let video_budget = (p.limit - audio_bytes as f64).max(p.limit * 0.3);
            let mut v = video_budget * 8.0 / p.dur * 0.97;
            let mut last = String::new();
            for attempt in 0..3 {
                let stage = if attempt == 0 { "Compression…" } else { "Ajustement du poids…" };
                let lo = 3.0 + attempt as f64 * 10.0;
                let (dims, pk) = encode_video(app, job, src, info, t_in, t_out, (p.width, p.height, p.fps), v as u32, s.sharpen || up, (lo, 98.0), stage)?;
                write_mp4(&out, dims, &pk, (&[], &[]), &audio)?;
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
    if let Ok(ni) = media_info(&target) {
        clip_index_set(&target, ni.duration, &ni.tracks);
    }
    progress(app, 100.0, "Terminé");
    Ok(target.to_string_lossy().to_string())
}

pub type SharedJob = Arc<Mutex<Option<Arc<Job>>>>;
