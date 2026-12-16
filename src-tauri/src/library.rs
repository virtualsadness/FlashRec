//! Bibliothèque : clips, dossiers, miniatures, renommer, copier, mettre à la corbeille.
//! Mêmes fichiers que FlashRec 1 (index clips.json, miniatures « Dossier__nom.jpg »).
//! Un montage gardé à côté de l'original est une « recette » (fichier .flashrec de quelques Ko :
//! début, fin, volumes, effets) qui lit l'original : aucune vidéo en double sur le disque.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
use windows::core::PCWSTR;

use crate::config::local_dir;
use crate::recorder::thumbs_dir;

pub const RESERVED: &[&str] = &["exports", "captures"];
pub const RECIPE_EXT: &str = "flashrec";

/// Montage sans copie : ce qu'il faut garder de l'original.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Recipe {
    #[serde(default)]
    pub v: u32,
    /// l'original, par rapport au dossier des clips (« nom.mp4 » ou « Dossier/nom.mp4 »)
    #[serde(default)]
    pub source: String,
    pub t_in: f64,
    pub t_out: f64,
    #[serde(default)]
    pub volumes: Vec<f64>,
    /// mêmes effets que l'export (flou, ralenti, zoom)
    #[serde(default)]
    pub effects: Value,
}

pub fn is_recipe(p: &Path) -> bool {
    p.extension().map(|x| x.eq_ignore_ascii_case(RECIPE_EXT)).unwrap_or(false)
}

fn is_clip(p: &Path) -> bool {
    p.extension().map(|x| x.eq_ignore_ascii_case("mp4") || x.eq_ignore_ascii_case(RECIPE_EXT)).unwrap_or(false)
}

pub fn read_recipe(p: &Path) -> Option<Recipe> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

pub fn recipe_source(r: &Recipe, root: &Path) -> PathBuf {
    root.join(r.source.replace('/', "\\"))
}

/// Durée du montage (le ralenti allonge son passage).
pub fn recipe_duration(r: &Recipe) -> f64 {
    let mut d = (r.t_out - r.t_in).max(0.0);
    if let Some(p) = r.effects.get("passage").filter(|p| !p.is_null()) {
        let f = |k: &str| p.get(k).and_then(|v| v.as_f64());
        if let (Some(a), Some(b), Some(k)) = (f("a"), f("b"), f("speed")) {
            let over = (b.min(r.t_out) - a.max(r.t_in)).max(0.0);
            if k > 0.01 {
                d += over * (1.0 / k - 1.0);
            }
        }
    }
    d
}

/// Toutes les recettes (Mes clips et les dossiers).
pub fn all_recipes(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    if let Ok(rd) = std::fs::read_dir(root) {
        dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    }
    dirs.iter()
        .flat_map(|d| std::fs::read_dir(d).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| is_recipe(p)).collect::<Vec<_>>()).unwrap_or_default())
        .collect()
}

/// Les montages qui lisent ce clip.
pub fn dependents(p: &Path, root: &Path) -> Vec<PathBuf> {
    let key = rel_key(p, root);
    all_recipes(root).into_iter().filter(|r| read_recipe(r).is_some_and(|x| x.source == key)).collect()
}

/// Enregistre un montage : nouveau fichier à côté de l'original, ou mise à jour de `existing`.
pub fn save_recipe(root: &Path, src: &Path, mut r: Recipe, existing: Option<&Path>) -> Result<String, String> {
    r.v = 1;
    r.source = rel_key(src, root);
    let out = match existing {
        Some(e) => e.to_path_buf(),
        None => {
            let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
            let mut t = src.with_file_name(format!("{stem} (montage).{RECIPE_EXT}"));
            let mut n = 2;
            while t.exists() || t.with_extension("mp4").exists() {
                t = src.with_file_name(format!("{stem} (montage {n}).{RECIPE_EXT}"));
                n += 1;
            }
            t
        }
    };
    let json = serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?;
    std::fs::write(&out, json).map_err(|e| format!("Impossible d'enregistrer le montage : {e}"))?;
    let _ = std::fs::remove_file(thumb_file(&out, root)); // début changé : nouvelle miniature
    Ok(out.to_string_lossy().into())
}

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
    pub fav: bool,
    /// montage sans copie : sa recette, et le chemin de l'original lu
    pub recipe: Option<Recipe>,
    pub src: String,
    /// version améliorée par l'IA : l'original (s'il existe encore) et l'heure de l'original où elle commence
    pub ai_src: String,
    pub ai_t: f64,
}

#[derive(Serialize)]
pub struct FolderInfo {
    pub name: String,
    pub count: usize,
    pub size: u64,
}

pub fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !"<>:\"/\\|?*".contains(*c)).collect::<String>().trim().trim_end_matches('.').to_string()
}

fn index_file() -> PathBuf {
    local_dir().join("clips.json")
}

pub fn index() -> Map<String, Value> {
    crate::config::read_json(&index_file()).unwrap_or_default()
}

fn save_index(m: &Map<String, Value>) {
    let _ = crate::config::write_safe(&index_file(), serde_json::to_string(m).unwrap_or_default().as_bytes());
}

/// Lit, change et réécrit clips.json, une écriture à la fois (les miniatures se font en parallèle).
/// Si le fichier existe mais ne se lit pas (en cours d'écriture), on n'écrit rien : sinon l'index repartirait de zéro
/// et les favoris, montages et liens IA seraient perdus.
pub fn update_index(f: impl FnOnce(&mut Map<String, Value>)) {
    let _g = crate::recorder::INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let file = index_file();
    let mut idx = if file.exists() || file.with_extension("json.bak").exists() {
        match crate::config::read_json::<Map<String, Value>>(&file) {
            Some(m) => m,
            None => return,
        }
    } else {
        Map::new()
    };
    f(&mut idx);
    save_index(&idx);
}

/// Clé d'un clip : « nom.mp4 » à la racine, « Dossier/nom.mp4 » dans un dossier.
pub fn rel_key(p: &Path, root: &Path) -> String {
    p.strip_prefix(root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| p.file_name().unwrap_or_default().to_string_lossy().into())
}

pub fn thumb_file(p: &Path, root: &Path) -> PathBuf {
    let key = rel_key(p, root);
    let suffix = format!(".{RECIPE_EXT}");
    let stem = match key.strip_suffix(&suffix) {
        Some(s) => format!("{s}.montage"),
        None => key.strip_suffix(".mp4").unwrap_or(&key).to_string(),
    }
    .replace('/', "__");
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
    let fav = e.and_then(|v| v.get("fav")).and_then(|v| v.as_bool()).unwrap_or(false);
    let mtime = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
    let thumb = if th.exists() { th.to_string_lossy().into() } else { String::new() };
    if is_recipe(p) {
        // montage : les pistes et applis sont celles de l'original (qui doit encore exister)
        let r = read_recipe(p)?;
        let src = recipe_source(&r, root);
        if !src.exists() {
            return None;
        }
        let se = idx.get(&src.file_name()?.to_string_lossy().to_string());
        let sarr = |k: &str| -> Vec<String> {
            se.and_then(|v| v.get(k)).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
        };
        return Some(ClipInfo {
            path: p.to_string_lossy().into(),
            name: p.file_stem()?.to_string_lossy().into(),
            size: md.len(),
            mtime,
            duration: recipe_duration(&r),
            apps: sarr("apps"),
            tracks: sarr("tracks"),
            thumb,
            fav,
            src: src.to_string_lossy().into(),
            recipe: Some(r),
            ai_src: String::new(),
            ai_t: 0.0,
        });
    }
    let ai_src = e
        .and_then(|v| v.get("ai_of"))
        .and_then(|v| v.as_str())
        .map(|k| root.join(k.replace('/', "\\")))
        .filter(|s| s.exists())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ai_t = e.and_then(|v| v.get("ai_t")).and_then(|v| v.as_f64()).unwrap_or(0.0);
    Some(ClipInfo {
        path: p.to_string_lossy().into(),
        name: p.file_stem()?.to_string_lossy().into(),
        size: md.len(),
        mtime,
        duration: e.and_then(|v| v.get("duration")).and_then(|v| v.as_f64()).unwrap_or(0.0),
        apps: arr("apps"),
        tracks: arr("tracks"),
        thumb,
        fav,
        recipe: None,
        src: String::new(),
        ai_src,
        ai_t,
    })
}

/// Relie une version améliorée par l'IA à son original (comparaison avant / après), avec les applis de l'original.
pub fn link_ai(dst: &Path, src: &Path, t: f64, root: &Path) {
    let apps = index().get(&src.file_name().unwrap_or_default().to_string_lossy().to_string()).and_then(|v| v.get("apps").cloned());
    set_meta(dst, "ai_of", rel_key(src, root).into());
    set_meta(dst, "ai_t", t.into());
    if let Some(a) = apps {
        set_meta(dst, "apps", a);
    }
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
                .filter(|p| is_clip(p))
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
                .map(|e| {
                    let sizes: Vec<u64> = std::fs::read_dir(e.path())
                        .map(|r| r.flatten().filter(|x| is_clip(&x.path())).map(|x| x.metadata().map(|m| m.len()).unwrap_or(0)).collect())
                        .unwrap_or_default();
                    FolderInfo { name: e.file_name().to_string_lossy().into(), count: sizes.len(), size: sizes.iter().sum() }
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|f| f.name.to_lowercase());
    v
}

/// Miniature + durée d'un clip (calculées si besoin). Renvoie le chemin de la miniature.
pub fn ensure_thumb(p: &Path, root: &Path) -> (String, f64) {
    let th = thumb_file(p, root);
    if is_recipe(p) {
        let Some(r) = read_recipe(p) else { return (String::new(), 0.0) };
        let dur = recipe_duration(&r);
        if !th.exists() {
            crate::editor::thumbnail(&recipe_source(&r, root), &th, r.t_in + ((r.t_out - r.t_in) / 2.0).min(1.0));
        }
        return (if th.exists() { th.to_string_lossy().into() } else { String::new() }, dur);
    }
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
    let mut dur = index().get(&name).and_then(|v| v.get("duration")).and_then(|v| v.as_f64()).unwrap_or(0.0);
    if dur <= 0.0 {
        dur = crate::native::reader::probe(p).map(|i| i.duration).unwrap_or(0.0);
        update_index(|idx| {
            let e = idx.entry(name).or_insert_with(|| serde_json::json!({ "apps": [], "tracks": [] }));
            if let Some(o) = e.as_object_mut() {
                o.insert("duration".into(), dur.into());
            }
        });
    }
    if !th.exists() {
        crate::editor::thumbnail(p, &th, (dur / 2.0).min(1.0));
    }
    (if th.exists() { th.to_string_lossy().into() } else { String::new() }, dur)
}

/// Change une info d'un clip dans clips.json (favori).
fn set_meta(p: &Path, key: &str, value: Value) {
    update_index(|idx| {
        let e = idx.entry(p.file_name().unwrap_or_default().to_string_lossy().to_string()).or_insert_with(|| serde_json::json!({ "apps": [], "tracks": [] }));
        if let Some(o) = e.as_object_mut() {
            o.insert(key.into(), value);
        }
    });
}

pub fn set_fav(p: &Path, on: bool) {
    set_meta(p, "fav", on.into());
}

/// Nettoyage automatique : les clips de « Mes clips » plus vieux que `days` jours vont à la corbeille.
/// Jamais les favoris, jamais les clips rangés dans un dossier, jamais les exports. Renvoie le nombre de clips enlevés.
pub fn auto_clean(root: &Path, days: u64) -> usize {
    if days == 0 {
        return 0;
    }
    let limit = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
    let idx = index();
    // un clip lu par un montage est gardé (sinon le montage disparaîtrait)
    let used: Vec<String> = all_recipes(root).iter().filter_map(|r| read_recipe(r)).map(|r| r.source).collect();
    let mut n = 0;
    for c in list_clips(root, None) {
        let p = Path::new(&c.path);
        if c.recipe.is_some() || used.contains(&rel_key(p, root)) {
            continue;
        }
        let old = p.metadata().and_then(|m| m.modified()).map(|t| t < limit).unwrap_or(false);
        let fav = idx.get(&p.file_name().unwrap_or_default().to_string_lossy().to_string()).and_then(|v| v.get("fav")).and_then(|v| v.as_bool()).unwrap_or(false);
        if old && !fav && recycle(p) {
            let _ = std::fs::remove_file(thumb_file(p, root));
            n += 1;
        }
    }
    n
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
    let ext = p.extension().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
    let dst = p.with_file_name(format!("{n}.{ext}"));
    if dst.exists() || dst.with_extension(if is_recipe(p) { "mp4" } else { RECIPE_EXT }).exists() {
        return Err("Un clip porte déjà ce nom.".into());
    }
    let old_th = thumb_file(p, root);
    let users = if is_recipe(p) { Vec::new() } else { dependents(p, root) };
    std::fs::rename(p, &dst).map_err(|e| e.to_string())?;
    // les montages suivent l'original renommé
    let key = rel_key(&dst, root);
    for u in users {
        if let Some(mut r) = read_recipe(&u) {
            r.source = key.clone();
            let _ = std::fs::write(&u, serde_json::to_string_pretty(&r).unwrap_or_default());
        }
    }
    let _ = std::fs::rename(old_th, thumb_file(&dst, root));
    let old_key = rel_key(p, root);
    update_index(|idx| {
        if let Some(v) = idx.remove(&p.file_name().unwrap().to_string_lossy().to_string()) {
            idx.insert(dst.file_name().unwrap().to_string_lossy().into(), v);
        }
        // les versions IA suivent aussi l'original renommé
        for v in idx.values_mut() {
            if v.get("ai_of").and_then(|x| x.as_str()) == Some(old_key.as_str()) {
                v["ai_of"] = key.clone().into();
            }
        }
    });
    Ok(dst.to_string_lossy().into())
}

/// Deux noms du même fichier sur le disque ? (les anciennes copies dans les dossiers sont des liens vers l'original)
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let id = |p: &Path| {
        let f = std::fs::File::open(p).ok()?;
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut i).ok()? };
        Some((i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow))
    };
    matches!((id(a), id(b)), (Some(x), Some(y)) if x == y)
}

/// Les montages et les versions IA qui lisaient `old` lisent maintenant `new` (clés « Dossier/nom.mp4 »).
fn follow(root: &Path, map: impl Fn(&str) -> Option<String>) {
    for u in all_recipes(root) {
        if let Some(mut r) = read_recipe(&u) {
            if let Some(k) = map(&r.source) {
                r.source = k;
                let _ = std::fs::write(&u, serde_json::to_string_pretty(&r).unwrap_or_default());
            }
        }
    }
    update_index(|idx| {
        for v in idx.values_mut() {
            if let Some(k) = v.get("ai_of").and_then(|x| x.as_str()).and_then(&map) {
                v["ai_of"] = k.into();
            }
        }
    });
}

/// Déplace un clip dans un groupe, ou dans Mes clips (None). Les montages et versions IA qui le lisent suivent.
pub fn move_clip(p: &Path, root: &Path, folder: Option<&str>) -> Result<String, String> {
    let dir = match folder {
        Some(f) if !f.is_empty() => root.join(f),
        _ => root.to_path_buf(),
    };
    if p.parent() == Some(dir.as_path()) {
        return Ok(p.to_string_lossy().into());
    }
    if !dir.is_dir() {
        return Err("Ce groupe n'existe plus.".into());
    }
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = if is_recipe(p) { RECIPE_EXT } else { "mp4" };
    let old_key = rel_key(p, root);
    let old_th = thumb_file(p, root);
    let mut dst = dir.join(format!("{stem}.{ext}"));
    if dst.exists() && same_file(p, &dst) {
        // déjà rangé ici par une ancienne version (même fichier, deux noms) : un seul nom suffit, rien n'est perdu
        std::fs::remove_file(p).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&old_th);
    } else {
        let mut n = 2;
        while dst.exists() {
            dst = dir.join(format!("{stem} ({n}).{ext}"));
            n += 1;
        }
        std::fs::rename(p, &dst).map_err(|e| format!("Impossible de déplacer le clip : {e}"))?;
        let _ = std::fs::rename(&old_th, thumb_file(&dst, root));
        // l'index se fait par nom de fichier : rien à changer sauf si le nom a changé
        let (a, b) = (p.file_name().unwrap_or_default().to_string_lossy().to_string(), dst.file_name().unwrap_or_default().to_string_lossy().to_string());
        if a != b {
            update_index(|idx| {
                if let Some(v) = idx.get(&a).cloned() {
                    idx.insert(b, v);
                }
            });
        }
    }
    let key = rel_key(&dst, root);
    follow(root, |k| (k == old_key).then(|| key.clone()));
    Ok(dst.to_string_lossy().into())
}

/// Renomme un groupe : ses clips, miniatures, montages et versions IA suivent.
pub fn rename_folder(root: &Path, old: &str, new: &str) -> Result<(), String> {
    let (from, to) = (root.join(old), root.join(new));
    if to.exists() && !old.eq_ignore_ascii_case(new) {
        return Err("Un groupe porte déjà ce nom.".into());
    }
    let clips: Vec<PathBuf> = std::fs::read_dir(&from).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| is_clip(p)).collect()).unwrap_or_default();
    std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
    for p in clips {
        let _ = std::fs::rename(thumb_file(&p, root), thumb_file(&to.join(p.file_name().unwrap_or_default()), root));
    }
    let pre = format!("{old}/");
    follow(root, |k| k.strip_prefix(&pre).map(|r| format!("{new}/{r}")));
    Ok(())
}

/// Copie un clip dans un dossier (l'original reste). Renvoie le chemin de la copie.
pub fn copy_into(p: &Path, root: &Path, folder: &str) -> Result<String, String> {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = p.file_stem().unwrap().to_string_lossy().to_string();
    let ext = if is_recipe(p) { RECIPE_EXT } else { "mp4" };
    let mut dst = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while dst.exists() {
        dst = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    // vidéo : second nom pour le même fichier sur le disque (aucune place en plus), sinon vraie copie
    if is_recipe(p) || std::fs::hard_link(p, &dst).is_err() {
        std::fs::copy(p, &dst).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::copy(thumb_file(p, root), thumb_file(&dst, root));
    update_index(|idx| {
        if let Some(v) = idx.get(&p.file_name().unwrap().to_string_lossy().to_string()).cloned() {
            idx.insert(dst.file_name().unwrap().to_string_lossy().into(), v);
        }
    });
    Ok(dst.to_string_lossy().into())
}

#[cfg(test)]
mod tests_groupes {
    use super::*;

    #[test]
    fn deplacer_et_renommer() {
        let t = std::env::temp_dir().join(format!("flashrec-groupes-{}", std::process::id()));
        unsafe { std::env::set_var("FLASHREC_TEST_DIR", &t) };
        let root = t.join("clips");
        std::fs::create_dir_all(root.join("Cheat")).unwrap();
        std::fs::create_dir_all(t.join("local")).unwrap();
        let a = root.join("a.mp4");
        std::fs::write(&a, b"video").unwrap();
        let rec = save_recipe(&root, &a, Recipe { t_out: 1.0, ..Default::default() }, None).unwrap();
        std::fs::write(root.join("a (IA).mp4"), b"ia").unwrap();
        link_ai(&root.join("a (IA).mp4"), &a, 0.0, &root);
        set_fav(&a, true);
        // dans le groupe : plus dans Mes clips, montage et IA suivent, favori gardé
        let m = move_clip(&a, &root, Some("Cheat")).unwrap();
        assert!(!a.exists() && Path::new(&m).exists());
        assert!(!list_clips(&root, None).iter().any(|c| c.name == "a"));
        assert!(list_clips(&root, Some("Cheat")).iter().any(|c| c.name == "a" && c.fav));
        assert_eq!(read_recipe(Path::new(&rec)).unwrap().source, "Cheat/a.mp4");
        assert_eq!(index()["a (IA).mp4"]["ai_of"], "Cheat/a.mp4");
        // groupe renommé
        rename_folder(&root, "Cheat", "Triche").unwrap();
        assert_eq!(read_recipe(Path::new(&rec)).unwrap().source, "Triche/a.mp4");
        assert_eq!(index()["a (IA).mp4"]["ai_of"], "Triche/a.mp4");
        // retour dans Mes clips
        move_clip(&root.join("Triche/a.mp4"), &root, None).unwrap();
        assert!(a.exists());
        assert_eq!(read_recipe(Path::new(&rec)).unwrap().source, "a.mp4");
        // même nom, autre contenu : rien n'est écrasé
        std::fs::write(root.join("Triche/a.mp4"), b"autre").unwrap();
        let m = move_clip(&a, &root, Some("Triche")).unwrap();
        assert!(m.ends_with("a (2).mp4"));
        assert_eq!(std::fs::read(root.join("Triche/a.mp4")).unwrap(), b"autre");
        assert_eq!(std::fs::read(&m).unwrap(), b"video");
        // ancienne copie liée : un seul exemplaire reste
        let b = root.join("b.mp4");
        std::fs::write(&b, b"b").unwrap();
        std::fs::hard_link(&b, root.join("Triche/b.mp4")).unwrap();
        let m = move_clip(&b, &root, Some("Triche")).unwrap();
        assert!(!b.exists() && m.ends_with("b.mp4") && std::fs::read(&m).unwrap() == b"b");
        assert!(!root.join("Triche/b (2).mp4").exists());
        let _ = std::fs::remove_dir_all(&t);
    }
}
