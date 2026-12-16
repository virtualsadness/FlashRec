mod audio;
mod config;
mod discord;
mod editor;
mod hardware;
mod hotkeys;
mod library;
mod native;
mod presence;
mod recorder;
mod screenshot;
mod sound;
mod stats;
mod system;
mod webhook;
mod wincapture;

use std::sync::Arc;

use config::Config;
use hotkeys::{HotkeyEvent, Hotkeys};
use recorder::Recorder;
use serde_json::{Map, Value};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

pub struct Core {
    cfg: Arc<Config>,
    rec: Arc<Recorder>,
    keys: Hotkeys,
    job: editor::SharedJob,
}

// ------------------------------------------------------------------ actions
fn save_now(core: &Core) {
    if core.rec.status().state != "rec" {
        let _ = core_app(core).emit("toast", "L'enregistrement n'est pas actif.");
        return;
    }
    core.rec.save_clip(core.cfg.get_u64("save_seconds") as f64);
}

fn core_app(core: &Core) -> &AppHandle {
    core.rec.app()
}

fn screenshot_now(core: &Core) {
    let app = core_app(core).clone();
    let folder = core.cfg.clips_dir().join("Captures");
    let hwnd = core.rec.current_hwnd();
    let monitor = core.cfg.get_u64("monitor");
    let cfg = core.cfg.clone();
    std::thread::spawn(move || match screenshot::take(&folder, hwnd, monitor) {
        Ok(p) => {
            if cfg.get_bool("sound_on_save") {
                sound::play(&cfg);
            }
            let _ = app.emit("screenshot", p.to_string_lossy().to_string());
        }
        Err(e) if !e.is_empty() => {
            let _ = app.emit("toast", e);
        }
        Err(_) => {}
    });
}

// ------------------------------------------------------------------ commandes appelées par l'interface
#[tauri::command]
fn get_config(core: State<Core>) -> Map<String, Value> {
    core.cfg.all()
}

#[tauri::command]
fn set_config(core: State<Core>, key: String, value: Value) -> bool {
    let ok = core.cfg.set(&key, value.clone());
    match key.as_str() {
        "hotkey" => core.keys.set(0, value.as_str().unwrap_or_default()),
        "save_seconds" => core.rec.set_audio_seconds(),
        "record_mic" => core.rec.apply_mic(),
        "screenshot_hotkey" => core.keys.set(1, value.as_str().unwrap_or_default()),
        // ces réglages changent la capture : on relance l'enregistrement
        "fps" | "quality" | "codec" | "monitor" | "capture_mode" | "capture_exe" => {
            if core.rec.is_running() {
                core.rec.start();
            }
        }
        _ => {}
    }
    ok
}

#[tauri::command]
fn rec_status(core: State<Core>) -> recorder::Status {
    core.rec.status()
}

#[tauri::command]
fn toggle_pause(core: State<Core>) {
    if core.rec.is_running() {
        core.rec.stop();
    } else {
        core.rec.start();
    }
}

#[tauri::command]
fn save_clip(core: State<Core>) {
    save_now(&core);
}

#[tauri::command]
fn take_screenshot(core: State<Core>) {
    screenshot_now(&core);
}

#[tauri::command]
fn hotkeys_suspend(core: State<Core>) {
    core.keys.suspend();
}

#[tauri::command]
fn hotkeys_resume(core: State<Core>) {
    core.keys.reload();
}

#[tauri::command]
fn buffered_seconds(core: State<Core>) -> f64 {
    core.rec.buffered_seconds()
}

#[tauri::command]
fn clips_dir(core: State<Core>) -> String {
    core.cfg.clips_dir().to_string_lossy().into_owned()
}

#[tauri::command]
fn open_captures(core: State<Core>) {
    let d = core.cfg.clips_dir().join("Captures");
    let _ = std::fs::create_dir_all(&d);
    let _ = std::process::Command::new("explorer").arg(d).spawn();
}

// ------------------------------------------------------------------ captures d'écran
#[derive(serde::Serialize)]
struct CaptureInfo {
    path: String,
    name: String,
    mtime: f64,
    size: u64,
}

fn captures_path(core: &Core) -> std::path::PathBuf {
    let d = core.cfg.clips_dir().join("Captures");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Vérifie que le fichier est bien une capture (dans le dossier Captures).
fn in_captures(core: &Core, path: &str) -> Result<std::path::PathBuf, String> {
    let p = std::path::PathBuf::from(path);
    if p.parent() != Some(captures_path(core).as_path()) {
        return Err("Ce fichier n'est pas une capture".into());
    }
    Ok(p)
}

#[tauri::command]
fn captures_dir(core: State<Core>) -> String {
    captures_path(&core).to_string_lossy().into_owned()
}

#[tauri::command(async)]
fn list_captures(core: State<Core>) -> Vec<CaptureInfo> {
    let mut v: Vec<CaptureInfo> = std::fs::read_dir(captures_path(&core))
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    n.ends_with(".png") || n.ends_with(".jpg") || n.ends_with(".jpeg") || n.ends_with(".webp")
                })
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
                    let p = e.path();
                    Some(CaptureInfo {
                        name: p.file_stem()?.to_string_lossy().into_owned(),
                        path: p.to_string_lossy().into_owned(),
                        mtime,
                        size: m.len(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.mtime.partial_cmp(&a.mtime).unwrap_or(std::cmp::Ordering::Equal));
    v
}

#[tauri::command]
fn copy_capture(core: State<Core>, path: String) -> Result<bool, String> {
    let p = in_captures(&core, &path)?;
    Ok(screenshot::copy_files_to_clipboard(&[p]))
}

#[tauri::command]
fn delete_capture(core: State<Core>, path: String) -> Result<(), String> {
    let p = in_captures(&core, &path)?;
    if library::recycle(&p) { Ok(()) } else { Err("Impossible de supprimer la capture".into()) }
}

// ------------------------------------------------------------------ bibliothèque
#[tauri::command(async)]
fn list_clips(core: State<Core>, folder: Option<String>) -> Vec<library::ClipInfo> {
    library::list_clips(&core.cfg.clips_dir(), folder.as_deref())
}

#[tauri::command(async)]
fn list_folders(core: State<Core>) -> Vec<library::FolderInfo> {
    library::list_folders(&core.cfg.clips_dir())
}

#[tauri::command(async)]
fn clip_thumb(core: State<Core>, path: String) -> (String, f64) {
    library::ensure_thumb(std::path::Path::new(&path), &core.cfg.clips_dir())
}

#[tauri::command]
fn create_folder(core: State<Core>, name: String) -> Result<String, String> {
    let n = library::clean_name(&name);
    if n.is_empty() || library::RESERVED.contains(&n.to_lowercase().as_str()) {
        return Err("Ce nom de groupe n'est pas possible.".into());
    }
    std::fs::create_dir_all(core.cfg.clips_dir().join(&n)).map_err(|e| e.to_string())?;
    Ok(n)
}

#[tauri::command]
fn rename_folder(core: State<Core>, old: String, new: String) -> Result<String, String> {
    let n = library::clean_name(&new);
    if n.is_empty() || library::RESERVED.contains(&n.to_lowercase().as_str()) {
        return Err("Ce nom de groupe n'est pas possible.".into());
    }
    library::rename_folder(&core.cfg.clips_dir(), &old, &n)?;
    Ok(n)
}

/// Range un clip dans un groupe (folder) ou le remet dans Mes clips (None).
#[tauri::command(async)]
fn move_clip(core: State<Core>, path: String, folder: Option<String>) -> Result<String, String> {
    library::move_clip(std::path::Path::new(&path), &core.cfg.clips_dir(), folder.as_deref())
}

// ------------------------------------------------------------------ son de confirmation
#[tauri::command(async)]
fn read_sound(path: String) -> Result<Vec<u8>, String> {
    sound::read(&path)
}

#[tauri::command(async)]
fn save_sound(pcm: Vec<i16>) -> Result<(), String> {
    sound::save(pcm)
}

#[tauri::command]
fn play_sound(core: State<Core>) {
    sound::play(&core.cfg);
}

#[tauri::command(async)]
fn delete_folder(core: State<Core>, name: String) -> bool {
    library::recycle(&core.cfg.clips_dir().join(name))
}

#[tauri::command(async)]
fn copy_to_folder(core: State<Core>, path: String, folder: String) -> Result<String, String> {
    library::copy_into(std::path::Path::new(&path), &core.cfg.clips_dir(), &folder)
}

#[tauri::command]
fn rename_clip(core: State<Core>, path: String, name: String) -> Result<String, String> {
    library::rename_clip(std::path::Path::new(&path), &core.cfg.clips_dir(), &name)
}

#[derive(serde::Serialize)]
struct RecipeData {
    recipe: library::Recipe,
    src: String,
}

/// Montage sans copie : sa recette et le chemin de l'original.
#[tauri::command]
fn read_recipe(core: State<Core>, path: String) -> Result<RecipeData, String> {
    let r = library::read_recipe(std::path::Path::new(&path)).ok_or("Montage illisible")?;
    let src = library::recipe_source(&r, &core.cfg.clips_dir());
    if !src.exists() {
        return Err("L'original de ce montage n'existe plus.".into());
    }
    Ok(RecipeData { src: src.to_string_lossy().into(), recipe: r })
}

/// Enregistre un montage (nouveau, ou mise à jour de `existing`) qui lit `source`.
#[tauri::command]
fn save_recipe(core: State<Core>, source: String, recipe: library::Recipe, existing: Option<String>) -> Result<String, String> {
    library::save_recipe(&core.cfg.clips_dir(), std::path::Path::new(&source), recipe, existing.as_deref().map(std::path::Path::new))
}

/// Les montages qui lisent ce clip.
#[tauri::command]
fn clip_dependents(core: State<Core>, path: String) -> Vec<String> {
    library::dependents(std::path::Path::new(&path), &core.cfg.clips_dir()).iter().map(|p| p.to_string_lossy().to_string()).collect()
}

/// Amélioration IA (Real-ESRGAN) de la sélection : nouvelle vidéo à côté de l'original.
#[tauri::command(async)]
fn ai_enhance(app: AppHandle, core: State<Core>, path: String, t_in: f64, t_out: f64, volumes: Vec<f64>, motion: Option<editor::Motion>) -> Result<String, String> {
    let job = start_job(&core)?;
    let p = std::path::Path::new(&path);
    let r = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())
        .and_then(|res| editor::media_info(p).and_then(|info| editor::ai_enhance(&app, &job, p, &info, t_in, t_out, &volumes, motion, &res.join("realesrgan"), &core.cfg.clips_dir())));
    *core.job.lock().unwrap() = None;
    r
}

/// Transforme un montage en vraie vidéo.
#[tauri::command(async)]
fn bake_recipe(app: AppHandle, core: State<Core>, path: String) -> Result<String, String> {
    let job = start_job(&core)?;
    let r = editor::bake_recipe(&app, &job, std::path::Path::new(&path), &core.cfg.clips_dir());
    *core.job.lock().unwrap() = None;
    r
}

/// Remplace l'original par la version coupée, effets compris.
#[tauri::command(async)]
fn replace_with_effects(app: AppHandle, core: State<Core>, path: String, t_in: f64, t_out: f64, volumes: Vec<f64>, effects: serde_json::Value) -> Result<String, String> {
    let job = start_job(&core)?;
    let r = editor::replace_with_effects(&app, &job, std::path::Path::new(&path), t_in, t_out, &volumes, &effects, &core.cfg.clips_dir());
    *core.job.lock().unwrap() = None;
    r
}

#[tauri::command(async)]
fn delete_clip(path: String) -> bool {
    library::recycle(std::path::Path::new(&path))
}

#[tauri::command]
fn copy_clip(path: String) -> bool {
    screenshot::copy_files_to_clipboard(&[std::path::PathBuf::from(path)])
}

// ------------------------------------------------------------------ réglages
#[derive(serde::Serialize)]
struct Sources {
    screens: Vec<system::Screen>,
    apps: Vec<(String, String)>, // (exe, nom affiché)
}

#[tauri::command(async)]
fn capture_sources() -> Sources {
    let apps = wincapture::list_apps()
        .into_iter()
        .map(|w| (w.exe.clone(), wincapture::friendly_name(&w.exe)))
        .collect();
    Sources { screens: system::screens(), apps }
}

#[tauri::command]
fn set_autostart(core: State<Core>, on: bool) -> Result<(), String> {
    system::set_autostart(on)?;
    core.cfg.set("autostart", on.into());
    Ok(())
}

#[tauri::command]
fn rec_sources(core: State<Core>) -> Vec<String> {
    core.rec.active_sources()
}

// ------------------------------------------------------------------ éditeur

#[derive(serde::Serialize)]
struct EditorData {
    info: editor::MediaInfo,
    audio: Vec<String>,
}

#[tauri::command(async)]
fn editor_open(path: String) -> Result<EditorData, String> {
    editor::clean_tmp();
    let p = std::path::Path::new(&path);
    let info = editor::media_info(p)?;
    let audio = editor::extract_tracks(p, info.tracks.len())?;
    Ok(EditorData { info, audio })
}

/// Lecteur : chaque piste son en WAV pour les entendre toutes ensemble.
#[tauri::command(async)]
fn watch_audio(path: String) -> Result<Vec<String>, String> {
    let dir = recorder::temp_dir().join("watch");
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let p = std::path::Path::new(&path);
    let info = editor::media_info(p)?;
    editor::extract_tracks_in(p, info.tracks.len(), &dir)
}

#[tauri::command(async)]
fn editor_frames(path: String, duration: f64) -> Result<Vec<String>, String> {
    Ok(editor::extract_frames(std::path::Path::new(&path), duration, 14))
}

/// Analyse du PC et réglages conseillés (calculée une fois).
#[tauri::command(async)]
fn pc_analysis() -> hardware::Analysis {
    static A: std::sync::OnceLock<hardware::Analysis> = std::sync::OnceLock::new();
    A.get_or_init(hardware::analyse).clone()
}

/// L'export Discord peut-il se faire en AV1 sur ce PC ?
#[tauri::command]
fn av1_supported() -> bool {
    editor::av1_ok()
}

#[tauri::command(async)]
fn export_plan(path: String, settings: editor::ExportSettings) -> Result<editor::Plan, String> {
    let info = editor::media_info(std::path::Path::new(&path))?;
    Ok(editor::plan(&settings, &info))
}

fn start_job(core: &Core) -> Result<Arc<editor::Job>, String> {
    let mut slot = core.job.lock().unwrap();
    if slot.is_some() {
        return Err("Un export est déjà en cours.".into());
    }
    let j = Arc::new(editor::Job::default());
    *slot = Some(j.clone());
    Ok(j)
}

#[tauri::command(async)]
fn export_clip(app: AppHandle, core: State<Core>, path: String, settings: editor::ExportSettings) -> Result<(String, u64), String> {
    let job = start_job(&core)?;
    let p = std::path::Path::new(&path);
    let r = editor::media_info(p).and_then(|info| {
        editor::export(&app, &job, p, &info, &settings, &core.cfg.clips_dir().join("Exports"))
    });
    *core.job.lock().unwrap() = None;
    let out = r?;
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    screenshot::copy_files_to_clipboard(&[std::path::PathBuf::from(&out)]);
    Ok((out, size))
}

#[tauri::command(async)]
fn save_edit(app: AppHandle, core: State<Core>, path: String, t_in: f64, t_out: f64, tracks: Vec<editor::SaveTrack>, replace: bool) -> Result<String, String> {
    let job = start_job(&core)?;
    let p = std::path::Path::new(&path);
    let r = editor::media_info(p).and_then(|info| {
        editor::save_edit(&app, &job, p, &info, t_in, t_out, &tracks, replace, &core.cfg.get_str("quality"), &core.cfg.clips_dir())
    });
    *core.job.lock().unwrap() = None;
    r
}

#[tauri::command(async)]
fn make_montage(app: AppHandle, core: State<Core>, paths: Vec<String>) -> Result<String, String> {
    let job = start_job(&core)?;
    let list: Vec<std::path::PathBuf> = paths.iter().map(std::path::PathBuf::from).collect();
    let r = editor::montage(&app, &job, &list, &core.cfg.get_str("quality"), &core.cfg.clips_dir());
    *core.job.lock().unwrap() = None;
    r
}

#[tauri::command]
fn set_favorite(path: String, on: bool) {
    library::set_fav(std::path::Path::new(&path), on);
}

/// Envoie un clip (ou un simple message de test) dans le salon Discord choisi dans les réglages.
#[tauri::command(async)]
fn send_webhook(core: State<Core>, path: Option<String>, message: String, url: Option<String>) -> Result<(), String> {
    let url = url.unwrap_or_else(|| core.cfg.get_str("discord_webhook"));
    if url.trim().is_empty() {
        return Err("Aucun salon Discord choisi : colle le lien du webhook dans Réglages → Envoi.".into());
    }
    let limit = core.cfg.get("discord_limit_mb").as_f64().unwrap_or(10.0).max(10.0);
    webhook::send(&url, path.as_deref().map(std::path::Path::new), &message, limit)
}

#[tauri::command]
fn cancel_job(core: State<Core>) {
    if let Some(j) = core.job.lock().unwrap().as_ref() {
        j.cancel();
    }
}

/// Mode auto-test (versions de développement uniquement) : rien sans FLASHREC_SELFTEST.
#[tauri::command]
fn selftest_mode() -> String {
    if cfg!(debug_assertions) { std::env::var("FLASHREC_SELFTEST").unwrap_or_default() } else { String::new() }
}

#[tauri::command]
fn selftest_mode_arg() -> String {
    if cfg!(debug_assertions) { std::env::var("FLASHREC_SELFTEST_ARG").unwrap_or_default() } else { String::new() }
}

#[tauri::command]
fn selftest_log(msg: String) {
    if cfg!(debug_assertions) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(config::local_dir().join("selftest.log")) {
            let _ = writeln!(f, "{msg}");
        }
    }
}

// ------------------------------------------------------------------ compte Discord
#[tauri::command]
fn discord_account() -> Option<discord::Account> {
    discord::current()
}

/// Ouvre un salon dans l'appli Discord (sinon dans le navigateur).
#[tauri::command]
fn open_discord_channel(app: AppHandle, link: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let (g, c) = webhook::channel(&link).ok_or("Ce lien n'est pas un lien de salon Discord : dans Discord, clic droit sur le salon → Copier le lien.")?;
    app.opener()
        .open_url(format!("discord://-/channels/{g}/{c}"), None::<&str>)
        .or_else(|_| app.opener().open_url(format!("https://discord.com/channels/{g}/{c}"), None::<&str>))
        .map_err(|e| format!("Impossible d'ouvrir Discord : {e}"))
}

#[tauri::command(async)]
fn discord_login(app: AppHandle, core: State<Core>) -> Result<discord::Account, String> {
    let custom = core.cfg.get_str("discord_client_id");
    let id = if custom.is_empty() { discord::CLIENT_ID.to_string() } else { custom };
    let acc = discord::login(&id, |url| {
        use tauri_plugin_opener::OpenerExt;
        let _ = app.opener().open_url(url, None::<&str>);
    })?;
    show_main(&app);
    Ok(acc)
}

#[derive(serde::Serialize)]
struct PresenceInfo {
    started: u64,
    connected: bool,
}

#[tauri::command]
fn presence_info() -> PresenceInfo {
    let (started, connected) = presence::info();
    PresenceInfo { started, connected }
}

#[tauri::command]
fn discord_logout() {
    discord::logout();
}

#[tauri::command]
fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

// ------------------------------------------------------------------ fonds d'écran importés
const BG_EXT: [&str; 11] = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", "mp4", "webm", "mov", "m4v"];

fn backgrounds_dir() -> std::path::PathBuf {
    let d = config::appdata_dir().join("backgrounds");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Copie l'image ou la vidéo dans %APPDATA%\FlashRec\backgrounds (elle reste même si l'originale bouge).
#[tauri::command]
fn import_background(path: String) -> Result<String, String> {
    let src = std::path::Path::new(&path);
    let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !BG_EXT.contains(&ext.as_str()) {
        return Err("Choisis une image (PNG, JPG, WEBP, GIF…) ou une vidéo (MP4, WEBM).".into());
    }
    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "fond".into());
    let dst = backgrounds_dir().join(format!("{}_{stem}.{ext}", chrono::Local::now().timestamp_millis()));
    std::fs::copy(src, &dst).map_err(|e| e.to_string())?;
    Ok(dst.to_string_lossy().to_string())
}

#[tauri::command]
fn list_backgrounds() -> Vec<String> {
    let mut v: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(backgrounds_dir())
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    BG_EXT.iter().any(|x| n.ends_with(&format!(".{x}")))
                })
                .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path().to_string_lossy().to_string()))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|x| x.1).collect()
}

#[tauri::command]
fn delete_background(path: String) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if p.parent() != Some(backgrounds_dir().as_path()) {
        return Err("Ce fichier n'est pas un fond importé".into());
    }
    std::fs::remove_file(p).map_err(|e| e.to_string())
}

/// Taille de départ adaptée à l'écran : 1420×880 au plus, sinon ~90 % de la zone utile (portable 1366×768),
/// centrée. F11 passe en plein écran.
fn fit_to_screen(w: &tauri::WebviewWindow) {
    let Ok(Some(m)) = w.current_monitor().or_else(|_| w.primary_monitor()) else { return };
    let scale = m.scale_factor();
    let area = m.work_area();
    let (aw, ah) = (area.size.width as f64 / scale, area.size.height as f64 / scale);
    let width = 1420f64.min((aw * 0.92).floor());
    let height = 880f64.min((ah * 0.92).floor());
    let _ = w.set_min_size(Some(tauri::LogicalSize::new(width.min(900.0), height.min(560.0))));
    let _ = w.set_size(tauri::LogicalSize::new(width, height));
    let x = area.position.x as f64 / scale + (aw - width) / 2.0;
    let y = area.position.y as f64 / scale + (ah - height) / 2.0;
    let _ = w.set_position(tauri::LogicalPosition::new(x.max(0.0), y.max(0.0)));
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Note dans flashrec.log toute erreur interne (avec l'endroit du code) au lieu de fermer FlashRec sans rien dire.
fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let th = std::thread::current().name().unwrap_or("?").to_string();
        recorder::log_event(&format!("ERREUR INTERNE (fil {th}) à {at} : {msg}"));
        eprintln!("panic à {at} : {msg}");
    }));
    // plantage natif (pilote, Windows) : on note au moins le code et l'adresse
    unsafe extern "system" fn on_crash(e: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
        unsafe {
            if let Some(r) = e.as_ref().and_then(|e| e.ExceptionRecord.as_ref()) {
                use windows::Win32::System::LibraryLoader::*;
                let addr = r.ExceptionAddress as usize;
                let mut m = windows::Win32::Foundation::HMODULE::default();
                let _ = GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, windows::core::PCWSTR(addr as *const u16), &mut m);
                let mut name = [0u16; 260];
                let n = GetModuleFileNameW(Some(m), &mut name) as usize;
                let module = String::from_utf16_lossy(&name[..n]);
                let th = std::thread::current().name().unwrap_or("?").to_string();
                recorder::log_event(&format!("PLANTAGE code {:#x} dans {} +{:#x} (fil {th})", r.ExceptionCode.0 as u32, module.rsplit('\\').next().unwrap_or(""), addr.wrapping_sub(m.0 as usize)));
            }
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    unsafe {
        windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(Some(on_crash));
    }
    // développement : pile d'appels dès la première violation d'accès / corruption du tas
    #[cfg(debug_assertions)]
    unsafe {
        unsafe extern "system" fn veh(e: *mut windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
            unsafe {
                if let Some(r) = e.as_ref().and_then(|e| e.ExceptionRecord.as_ref()) {
                    let c = r.ExceptionCode.0 as u32;
                    if c == 0xC000_0005 || c == 0xC000_0374 || c == 0xC000_0409 {
                        use windows::Win32::System::LibraryLoader::*;
                        let mut frames = [std::ptr::null_mut::<core::ffi::c_void>(); 40];
                        let n = windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(0, &mut frames, None) as usize;
                        let mut line = String::new();
                        for f in &frames[..n] {
                            let mut m = windows::Win32::Foundation::HMODULE::default();
                            let _ = GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, windows::core::PCWSTR(*f as *const u16), &mut m);
                            let mut name = [0u16; 260];
                            let k = GetModuleFileNameW(Some(m), &mut name) as usize;
                            let full = String::from_utf16_lossy(&name[..k]);
                            line += &format!(" <- {}+{:#x}", full.rsplit('\\').next().unwrap_or("?"), (*f as usize).wrapping_sub(m.0 as usize));
                        }
                        eprintln!("EXCEPTION {c:#x} MODULES{line}");
                    }
                }
            }
            0
        }
        windows::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(veh));
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_crash_log();
    let mut builder = tauri::Builder::default();
    // une seule copie de FlashRec : relancer l'appli ré-affiche la fenêtre existante
    // (sauf copie de test, en développement uniquement)
    if !(cfg!(debug_assertions) && std::env::var("FLASHREC_TEST_DIR").is_ok()) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)));
    }
    builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let cfg = Arc::new(Config::load());
            let rec = Recorder::new(app.handle().clone(), cfg.clone());
            let handle = app.handle().clone();
            let sound = cfg.clone();
            let keys = Hotkeys::start(
                vec![cfg.get_str("hotkey"), cfg.get_str("screenshot_hotkey")],
                Arc::new(move |ev| match ev {
                    HotkeyEvent::Pressed(i) => {
                        let core = handle.state::<Core>();
                        if i == 0 {
                            if sound.get_bool("sound_on_save") {
                                sound::play(&sound);
                            }
                            save_now(&core);
                        } else {
                            screenshot_now(&core);
                        }
                    }
                    HotkeyEvent::Failed(msg) => {
                        let _ = handle.emit("toast", msg);
                    }
                }),
            );
            presence::start(cfg.clone(), rec.clone());
            stats::start(cfg.clone());
            // nettoyage automatique des vieux clips (si activé), au démarrage puis toutes les 6 h
            {
                let (cfg2, app2) = (cfg.clone(), app.handle().clone());
                std::thread::spawn(move || loop {
                    std::thread::sleep(std::time::Duration::from_secs(90));
                    let days = cfg2.get_u64("auto_clean_days");
                    if days > 0 {
                        let n = library::auto_clean(&cfg2.clips_dir(), days);
                        if n > 0 {
                            recorder::log_event(&format!("nettoyage : {n} clip(s) de plus de {days} jours mis à la corbeille"));
                            let _ = app2.emit("auto-clean", n);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
                });
            }
            app.manage(Core { cfg, rec: rec.clone(), keys, job: Default::default() });
            rec.start();
            if cfg!(debug_assertions) && std::env::var("FLASHREC_SELFTEST").as_deref() == Ok("nvtest") {
                // banc d'essai qualité : FLASHREC_SELFTEST_ARG = "fichier|début|fin|Mo|priorité"
                let app2 = app.handle().clone();
                std::thread::spawn(move || {
                    let log = |m: String| {
                        use std::io::Write as _;
                        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(config::local_dir().join("selftest.log")) {
                            let _ = writeln!(f, "{m}");
                        }
                    };
                    let arg = std::env::var("FLASHREC_SELFTEST_ARG").unwrap_or_default();
                    let a: Vec<&str> = arg.split('|').collect();
                    let p = std::path::PathBuf::from(a[0]);
                    let num = |i: usize| a.get(i).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
                    match editor::media_info(&p) {
                        Ok(info) => {
                            let s = editor::ExportSettings {
                                preset: if a.get(6).is_some() { "custom".into() } else { "discord".into() }, t_in: num(1), t_out: num(2), volumes: vec![1.0; info.tracks.len()], target_mb: num(3),
                                height: a.get(6).and_then(|x| x.parse::<u32>().ok()), fps: None, priority: a.get(4).unwrap_or(&"sharp").to_string(), sharpen: a.get(7) == Some(&"sharp"), codec: a.get(5).unwrap_or(&"h264").to_string(), cq: 16,
                                effects: editor::Effects {
                                    motion: a.get(8).and_then(|x| x.parse::<f64>().ok()).filter(|m| *m > 0.0).map(|p| editor::Motion { a: num(1), b: num(2), strength: p / 100.0 }),
                                    blur: a.get(9).and_then(|x| x.parse::<f64>().ok()).map(|f| vec![vec![0.3, 0.3, 0.4, 0.4, num(1), num(2), f / 100.0]]).unwrap_or_default(),
                                    ..Default::default()
                                },
                            };
                            let t = std::time::Instant::now();
                            let r = editor::export(&app2, &job_fx(), &p, &info, &s, &p.parent().unwrap().join("nvtest"));
                            log(format!("SORTIE {:?} en {} ms", r, t.elapsed().as_millis()));
                        }
                        Err(e) => log(format!("SORTIE Err(infos {e})")),
                    }
                    log("FIN".into());
                });
            }
            if cfg!(debug_assertions) && std::env::var("FLASHREC_SELFTEST").as_deref() == Ok("edit") {
                // auto-test de l'éditeur sans FFmpeg, sur les clips de <clips>\edit
                let (app2, clips) = (app.handle().clone(), app.state::<Core>().cfg.clips_dir());
                std::thread::spawn(move || {
                    let log = |m: String| {
                        use std::io::Write as _;
                        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(config::local_dir().join("selftest.log")) {
                            let _ = writeln!(f, "{m}");
                        }
                    };
                    let dir = clips.join("edit");
                    for name in ["nouveau.mp4", "ancien.mp4", "bframes.mp4"] {
                        let p = dir.join(name);
                        let t = std::time::Instant::now();
                        let info = match editor::media_info(&p) {
                            Ok(i) => i,
                            Err(e) => {
                                log(format!("{name} : infos KO {e}"));
                                continue;
                            }
                        };
                        log(format!("{name} : {:.2}s {}x{} {} i/s pistes {:?} h264={} ({} ms)", info.duration, info.width, info.height, info.fps, info.tracks, info.h264, t.elapsed().as_millis()));
                        let t = std::time::Instant::now();
                        let r = editor::extract_tracks(&p, info.tracks.len());
                        log(format!("  pistes WAV : {:?} ({} ms)", r.map(|v| v.iter().map(|f| std::fs::metadata(f).map(|m| m.len() / 1024).unwrap_or(0)).collect::<Vec<_>>()), t.elapsed().as_millis()));
                        let t = std::time::Instant::now();
                        log(format!("  frise : {} images ({} ms)", editor::extract_frames(&p, info.duration, 14).len(), t.elapsed().as_millis()));
                        let th = dir.join(format!("{name}.jpg"));
                        log(format!("  miniature : {}", editor::thumbnail(&p, &th, 1.0)));
                        let job = editor::Job::default();
                        let tr: Vec<editor::SaveTrack> = info.tracks.iter().enumerate().map(|(i, n)| editor::SaveTrack { index: i, name: n.clone(), volume: if i == 0 { 1.0 } else { 0.5 } }).collect();
                        for (label, a, b) in [("copie", 0.0, info.duration), ("découpe", info.duration * 0.25, info.duration * 0.75)] {
                            let src = dir.join(format!("{label}_{name}"));
                            let _ = std::fs::copy(&p, &src);
                            let t = std::time::Instant::now();
                            let r = editor::save_edit(&app2, &job, &src, &info, a, b, &tr, true, "high", &clips);
                            log(format!("  sauvegarde {label} : {:?} ({} ms)", r.map(|o| editor::media_info(std::path::Path::new(&o)).map(|i| format!("{:.2}s {} pistes {:?}", i.duration, i.tracks.len(), i.tracks))), t.elapsed().as_millis()));
                        }
                        for preset in ["discord", "hq", "custom"] {
                            let s = editor::ExportSettings {
                                preset: preset.into(), t_in: 0.0, t_out: info.duration, volumes: vec![1.0; info.tracks.len()],
                                target_mb: if preset == "discord" { 10.0 } else { 0.0 },
                                height: if preset == "custom" { Some(720) } else { None }, fps: None, priority: "sharp".into(),
                                sharpen: false, codec: "h264".into(), cq: 18, effects: Default::default(),
                            };
                            let t = std::time::Instant::now();
                            let r = editor::export(&app2, &job, &p, &info, &s, &dir.join("exports"));
                            log(format!("  export {preset} ({}) : {:?} ({} ms)", editor::plan(&s, &info).text, r.map(|o| format!("{o} {:.2} Mo", std::fs::metadata(&o).map(|m| m.len()).unwrap_or(0) as f64 / 1e6)), t.elapsed().as_millis()));
                        }
                    }
                    // effets : flou + ralenti ×0,5 avec zoom ×2, puis assemblage de deux clips
                    let p = dir.join("nouveau.mp4");
                    if let Ok(info) = editor::media_info(&p) {
                        let d = info.duration;
                        let s = editor::ExportSettings {
                            preset: "hq".into(), t_in: 0.0, t_out: d, volumes: vec![1.0; info.tracks.len()], target_mb: 0.0,
                            height: None, fps: None, priority: "sharp".into(), sharpen: false, codec: "h264".into(), cq: 18,
                            effects: serde_json::from_value(serde_json::json!({
                                "blur": [[0.0, 0.0, 0.4, 0.3, 0.0, 1.5], [0.55, 0.6, 0.4, 0.35, 1.5, 99.0]],
                                "passage": { "a": d * 0.3, "b": d * 0.6, "speed": 0.5 },
                                "zoom": { "a": d * 0.7, "b": d * 0.95, "zoom": 2.0, "cx": 0.7, "cy": 0.6 }
                            })).unwrap(),
                        };
                        let t = std::time::Instant::now();
                        let r = editor::export(&app2, &job_fx(), &p, &info, &s, &dir.join("exports"));
                        log(format!("  effets (durée prévue {:.2}s) : {:?} ({} ms)", s.out_dur(), r.map(|o| editor::media_info(std::path::Path::new(&o)).map(|i| format!("{o} {:.2}s", i.duration))), t.elapsed().as_millis()));
                    }
                    let t = std::time::Instant::now();
                    let m = editor::montage(&app2, &job_fx(), &[dir.join("nouveau.mp4"), dir.join("ancien.mp4")], "high", &dir);
                    log(format!("montage : {:?} ({} ms)", m.map(|o| editor::media_info(std::path::Path::new(&o)).map(|i| format!("{o} {:.2}s pistes {:?}", i.duration, i.tracks))), t.elapsed().as_millis()));
                    log("FIN".into());
                });
            }
            if cfg!(debug_assertions) && std::env::var("FLASHREC_SELFTEST").as_deref() == Ok("rec") {
                // auto-test de l'enregistrement : un clip de 5 s puis une capture d'écran
                let (r, clips) = (rec.clone(), app.state::<Core>().cfg.clips_dir());
                let shots = clips.join("Captures");
                std::thread::spawn(move || {
                    let log = |m: String| {
                        use std::io::Write as _;
                        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(config::local_dir().join("selftest.log")) {
                            let _ = writeln!(f, "{m}");
                        }
                    };
                    std::thread::sleep(std::time::Duration::from_secs(9));
                    let s = r.status();
                    log(format!("etat={} encodeur={} tampon={:.1}s msg={}", s.state, s.encoder, r.buffered_seconds(), s.msg));
                    let t = std::time::Instant::now();
                    r.save_clip(5.0);
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    let found: Vec<String> = std::fs::read_dir(&clips).map(|d| d.flatten().map(|e| format!("{} ({} Ko)", e.file_name().to_string_lossy(), e.metadata().map(|m| m.len() / 1024).unwrap_or(0))).collect()).unwrap_or_default();
                    log(format!("après {:.1}s, clips : {found:?}", t.elapsed().as_secs_f64()));
                    log(format!("webhook factice : {:?}", webhook::send("https://discord.com/api/webhooks/1/flashrec-test-invalide", None, "test", 10.0)));
                    log(format!("lien non Discord : {:?}", webhook::send("https://exemple.com/hook", None, "test", 10.0)));
                    let t = std::time::Instant::now();
                    log(format!("capture : {:?} en {} ms", screenshot::take(&shots, 0, 0), t.elapsed().as_millis()));
                });
            }
            if let Some(w) = app.get_webview_window("main") {
                fit_to_screen(&w);
            }
            // lancé avec Windows : discret, seulement l'icône près de l'horloge
            if cfg!(debug_assertions) && std::env::var("FLASHREC_SELFTEST").is_ok() {
                // auto-test : fenêtre hors de l'écran, sans prendre le clavier ni apparaître dans la barre des tâches
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_focusable(false);
                    let _ = w.set_skip_taskbar(true);
                    let _ = w.set_position(tauri::PhysicalPosition::new(-4000, 100));
                    if let Some((tw, th)) = std::env::var("FLASHREC_TEST_SIZE").ok().and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?)))) {
                        let _ = w.set_min_size(None::<tauri::LogicalSize<f64>>);
                        let _ = w.set_size(tauri::LogicalSize::new(tw, th));
                    }
                    let _ = w.show();
                }
            } else if !std::env::args().any(|a| a == "--background") {
                show_main(app.handle());
            }

            // icône à côté de l'horloge : FlashRec continue d'enregistrer quand la fenêtre est fermée
            let open = MenuItem::with_id(app, "open", "Ouvrir FlashRec", true, None::<&str>)?;
            let save = MenuItem::with_id(app, "save", "Sauvegarder un clip", true, None::<&str>)?;
            let shot = MenuItem::with_id(app, "shot", "Capture d'écran", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quitter", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &save, &shot, &quit])?;
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("FlashRec")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "open" => show_main(app),
                    "save" => save_now(&app.state::<Core>()),
                    "shot" => screenshot_now(&app.state::<Core>()),
                    "quit" => {
                        app.state::<Core>().rec.stop();
                        app.exit(0)
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // × : on cache la fenêtre, l'enregistrement continue
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_config, set_config, rec_status, toggle_pause, save_clip, take_screenshot, hotkeys_suspend,
            hotkeys_resume, buffered_seconds, clips_dir, open_captures, list_clips, list_folders, clip_thumb,
            create_folder, rename_folder, delete_folder, copy_to_folder, move_clip, read_sound, save_sound, play_sound, rename_clip, delete_clip, copy_clip,
            capture_sources, set_autostart, rec_sources, editor_open, editor_frames, export_plan, av1_supported, pc_analysis, read_recipe, save_recipe, clip_dependents, bake_recipe, ai_enhance, replace_with_effects, export_clip, save_edit,
            cancel_job, selftest_mode, selftest_log, discord_account, discord_login, discord_logout, presence_info, app_version, import_background, list_backgrounds, delete_background, selftest_mode_arg, captures_dir, list_captures, copy_capture, delete_capture, watch_audio,
            make_montage, set_favorite, send_webhook, open_discord_channel
        ])
        .run(tauri::generate_context!())
        .expect("impossible de lancer FlashRec");
}

fn job_fx() -> editor::Job {
    editor::Job::default()
}

/// Développement : affiche d'où vient une demande de mémoire démesurée avant que l'appli ne s'arrête.
#[cfg(debug_assertions)]
mod alloc_watch {
    use std::alloc::{GlobalAlloc, Layout, System};
    struct Watch;
    unsafe impl GlobalAlloc for Watch {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            if l.size() > 64 << 30 {
                eprintln!("DEMANDE DEMESUREE {} octets\n{}", l.size(), std::backtrace::Backtrace::force_capture());
            }
            unsafe { System.alloc(l) }
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            if l.size() > 64 << 30 {
                eprintln!("DEMANDE DEMESUREE {} octets\n{}", l.size(), std::backtrace::Backtrace::force_capture());
            }
            unsafe { System.alloc_zeroed(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            if n > 64 << 30 {
                eprintln!("DEMANDE DEMESUREE {} octets\n{}", n, std::backtrace::Backtrace::force_capture());
            }
            unsafe { System.realloc(p, l, n) }
        }
    }
    #[global_allocator]
    static A: Watch = Watch;
}
