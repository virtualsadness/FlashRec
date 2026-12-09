//! Bibliothèque : clips, dossiers, miniatures, renommer, copier, mettre à la corbeille.
//! Mêmes fichiers que FlashRec 1 (index clips.json, miniatures « Dossier__nom.jpg »).

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::{Map, Value};
use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
use windows::core::PCWSTR;

use crate::config::local_dir;
use crate::ffmpeg;
use crate::recorder::thumbs_dir;

pub const RESERVED: &[&str] = &["exports", "captures"];

#[derive(Serialize, Clone)]
pub struct ClipInfo {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mtime: f64,
    pub duration: f64,
    pub apps: Vec<String>,
    pub tracks: Vec<String>,
    pub thumb: String, // chemin de la miniature (vide si pas encore faite)
}

#[derive(Serialize)]
pub struct FolderInfo {
    pub name: String,
    pub count: usize,
}

pub fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !"<>:\"/\\|?*".contains(*c)).collect::<String>().trim().trim_end_matches('.').to_string()
}

fn index_file() -> PathBuf {
    local_dir().join("clips.json")
}

pub fn index() -> Map<String, Value> {
    std::fs::read_to_string(index_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_index(m: &Map<String, Value>) {
    let _ = std::fs::write(index_file(), serde_json::to_string(m).unwrap_or_default());
}

/// Clé d'un clip : « nom.mp4 » à la racine, « Dossier/nom.mp4 » dans un dossier.
pub fn rel_key(p: &Path, root: &Path) -> String {
    p.strip_prefix(root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| p.file_name().unwrap_or_default().to_string_lossy().into())
}

pub fn thumb_file(p: &Path, root: &Path) -> PathBuf {
    let key = rel_key(p, root);
    let stem = key.strip_suffix(".mp4").unwrap_or(&key).replace('/', "__");
    thumbs_dir().join(format!("{stem}.jpg"))
}

fn info_for(p: &Path, root: &Path, idx: &Map<String, Value>) -> Option<ClipInfo> {
    let md = p.metadata().ok()?;
    let name = p.file_name()?.to_string_lossy().to_string();
    let e = idx.get(&name);
    let arr = |k: &str| -> Vec<String> {
        e.and_then(|v| v.get(k)).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    };
    let th = thumb_file(p, root);
    Some(ClipInfo {
        path: p.to_string_lossy().into(),
        name: p.file_stem()?.to_string_lossy().into(),
        size: md.len(),
        mtime: md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64(),
        duration: e.and_then(|v| v.get("duration")).and_then(|v| v.as_f64()).unwrap_or(0.0),
        apps: arr("apps"),
        tracks: arr("tracks"),
        thumb: if th.exists() { th.to_string_lossy().into() } else { String::new() },
    })
}

pub fn list_clips(root: &Path, folder: Option<&str>) -> Vec<ClipInfo> {
    let dir = match folder {
        Some(f) if !f.is_empty() => root.join(f),
        _ => root.to_path_buf(),
    };
    let idx = index();
    let mut v: Vec<ClipInfo> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("mp4")).unwrap_or(false))
                .filter_map(|p| info_for(&p, root, &idx))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.mtime.partial_cmp(&a.mtime).unwrap());
    v
}

pub fn list_folders(root: &Path) -> Vec<FolderInfo> {
    let mut v: Vec<FolderInfo> = std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .filter(|e| !RESERVED.contains(&e.file_name().to_string_lossy().to_lowercase().as_str()))
                .map(|e| FolderInfo {
                    name: e.file_name().to_string_lossy().into(),
                    count: std::fs::read_dir(e.path())
                        .map(|r| r.flatten().filter(|x| x.path().extension().map(|e| e == "mp4").unwrap_or(false)).count())
                        .unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|f| f.name.to_lowercase());
    v
}

/// Miniature + durée d'un clip (calculées si besoin). Renvoie le chemin de la miniature.
pub fn ensure_thumb(ff: &PathBuf, p: &Path, root: &Path) -> (String, f64) {
    let th = thumb_file(p, root);
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
    let mut idx = index();
    let mut dur = idx.get(&name).and_then(|v| v.get("duration")).and_then(|v| v.as_f64()).unwrap_or(0.0);
    if dur <= 0.0 {
        dur = ffmpeg::duration(ff, p).unwrap_or(0.0);
        let e = idx.entry(name).or_insert_with(|| serde_json::json!({ "apps": [], "tracks": [] }));
        if let Some(o) = e.as_object_mut() {
            o.insert("duration".into(), dur.into());
        }
        save_index(&idx);
    }
    if !th.exists() {
        ffmpeg::thumbnail(ff, p, &th, (dur / 2.0).min(1.0));
    }
    (if th.exists() { th.to_string_lossy().into() } else { String::new() }, dur)
}

/// Mettre à la corbeille (récupérable).
pub fn recycle(p: &Path) -> bool {
    let mut w: Vec<u16> = p.to_string_lossy().encode_utf16().collect();
    w.push(0);
    w.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(w.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !p.exists() }
}

pub fn rename_clip(p: &Path, root: &Path, new_name: &str) -> Result<String, String> {
    let n = clean_name(new_name);
    if n.is_empty() {
        return Err("Nom vide".into());
    }
    let dst = p.with_file_name(format!("{n}.mp4"));
    if dst.exists() {
        return Err("Un clip porte déjà ce nom.".into());
    }
    let old_th = thumb_file(p, root);
    std::fs::rename(p, &dst).map_err(|e| e.to_string())?;
    let _ = std::fs::rename(old_th, thumb_file(&dst, root));
    let mut idx = index();
    if let Some(v) = idx.remove(&p.file_name().unwrap().to_string_lossy().to_string()) {
        idx.insert(dst.file_name().unwrap().to_string_lossy().into(), v);
        save_index(&idx);
    }
    Ok(dst.to_string_lossy().into())
}

/// Copie un clip dans un dossier (l'original reste). Renvoie le chemin de la copie.
pub fn copy_into(p: &Path, root: &Path, folder: &str) -> Result<String, String> {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = p.file_stem().unwrap().to_string_lossy().to_string();
    let mut dst = dir.join(format!("{stem}.mp4"));
    let mut n = 2;
    while dst.exists() {
        dst = dir.join(format!("{stem} ({n}).mp4"));
        n += 1;
    }
    std::fs::copy(p, &dst).map_err(|e| e.to_string())?;
    let _ = std::fs::copy(thumb_file(p, root), thumb_file(&dst, root));
    let mut idx = index();
    if let Some(v) = idx.get(&p.file_name().unwrap().to_string_lossy().to_string()).cloned() {
        idx.insert(dst.file_name().unwrap().to_string_lossy().into(), v);
        save_index(&idx);
    }
    Ok(dst.to_string_lossy().into())
}
