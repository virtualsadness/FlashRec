// Statut Discord (« Joue à FlashRec ») : on parle à l'appli Discord ouverte sur ce PC par son canal local
// (\\.\pipe\discord-ipc-N), comme les jeux. Rien ne passe par internet depuis FlashRec, rien d'autre n'est envoyé
// que ce qui s'affiche sur le profil : l'état (enregistre / en pause), la durée du replay et le temps écoulé.
// Désactivable dans les réglages (« discord_presence »).
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::config::Config;
use crate::recorder::Recorder;

/// logo aux couleurs du thème choisi dans FlashRec (une image par thème dans FlashRec-releases)
fn logo(theme: &str) -> String {
    const THEMES: [&str; 8] = ["rouge", "sakura", "violet", "ocean", "emeraude", "or", "cyber", "glace"];
    let t = if THEMES.contains(&theme) { theme } else { "violet" };
    format!("https://raw.githubusercontent.com/virtualsadness/FlashRec-releases/main/logo-{t}.png")
}
const PAGE: &str = "https://github.com/virtualsadness/FlashRec-releases/releases/latest";

static STARTED: OnceLock<u64> = OnceLock::new();
static CONNECTED: AtomicBool = AtomicBool::new(false);

/// (lancement en secondes Unix, statut affiché sur Discord en ce moment)
pub fn info() -> (u64, bool) {
    (*STARTED.get().unwrap_or(&0), CONNECTED.load(Ordering::Relaxed))
}

fn frame(f: &mut File, op: u32, body: &Value) -> std::io::Result<Value> {
    let data = body.to_string().into_bytes();
    let mut buf = Vec::with_capacity(8 + data.len());
    buf.extend_from_slice(&op.to_le_bytes());
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(&data);
    f.write_all(&buf)?;
    // Discord répond à chaque message : on lit la réponse pour ne jamais remplir le canal
    let mut head = [0u8; 8];
    f.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if len > 1 << 20 {
        return Err(std::io::Error::other("réponse trop longue"));
    }
    let mut out = vec![0u8; len];
    f.read_exact(&mut out)?;
    let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    if op == 2 {
        return Err(std::io::Error::other("Discord a fermé la connexion"));
    }
    Ok(serde_json::from_slice(&out).unwrap_or(Value::Null))
}

fn connect(client_id: &str) -> Option<File> {
    for i in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        if let Ok(mut f) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            if frame(&mut f, 0, &json!({ "v": 1, "client_id": client_id })).is_ok() {
                return Some(f);
            }
        }
    }
    None
}

fn activity(cfg: &Config, rec: &Recorder, started: u64) -> Value {
    let en = cfg.get_str("lang") != "fr";
    let st = rec.status();
    let details = match (st.state.as_str(), en) {
        ("rec", false) => "Enregistre en continu",
        ("rec", true) => "Recording in the background",
        ("paused", false) => "En pause",
        ("paused", true) => "Paused",
        (_, false) => "Ouvert",
        (_, true) => "Open",
    };
    let secs = cfg.get_u64("save_seconds");
    let custom: String = cfg.get_str("discord_status").trim().chars().take(100).collect();
    let state = if !custom.is_empty() { custom } else if en { format!("{secs} s replay") } else { format!("Replay de {secs} s") };
    json!({
        "details": details,
        "state": state,
        "timestamps": { "start": started },
        "assets": { "large_image": logo(&cfg.get_str("theme")), "large_text": "FlashRec" },
        "buttons": [{ "label": if en { "Get FlashRec" } else { "Télécharger FlashRec" }, "url": PAGE }]
    })
}

pub fn start(cfg: Arc<Config>, rec: Arc<Recorder>) {
    std::thread::spawn(move || {
        let started = *STARTED.get_or_init(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
        let mut pipe: Option<File> = None;
        let mut sent = Value::Null;
        let mut nonce = 0u64;
        let mut wait = 0u32; // nouvel essai de connexion toutes les ~30 s si Discord est fermé
        loop {
            let on = cfg.get_bool("discord_presence");
            let mut cmd = |f: &mut File, act: Value| -> bool {
                nonce += 1;
                let pid = std::process::id();
                match frame(f, 1, &json!({ "cmd": "SET_ACTIVITY", "args": { "pid": pid, "activity": act }, "nonce": nonce.to_string() })) {
                    Ok(r) => {
                        if cfg!(debug_assertions) {
                            crate::recorder::log_event(&format!("Statut Discord (test) : {}", r["data"]));
                        }
                        if r["evt"] == "ERROR" {
                            crate::recorder::log_event(&format!("Statut Discord refusé : {}", r["data"]["message"]));
                        }
                        true
                    }
                    Err(_) => false,
                }
            };
            if !on {
                if let Some(mut f) = pipe.take() {
                    let _ = cmd(&mut f, Value::Null); // efface le statut tout de suite
                }
                sent = Value::Null;
            } else {
                if pipe.is_none() && wait == 0 {
                    let id = cfg.get_str("discord_client_id");
                    pipe = connect(if id.is_empty() { crate::discord::CLIENT_ID } else { &id });
                    if pipe.is_some() {
                        crate::recorder::log_event("Statut Discord : connecté à l'appli Discord");
                    }
                    sent = Value::Null;
                    wait = 6;
                }
                wait = wait.saturating_sub(1);
                if let Some(f) = pipe.as_mut() {
                    let act = activity(&cfg, &rec, started);
                    if act != sent {
                        if cmd(f, act.clone()) {
                            sent = act;
                        } else {
                            pipe = None; // Discord fermé : on réessaiera
                        }
                    }
                }
            }
            CONNECTED.store(on && pipe.is_some() && !sent.is_null(), Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}
