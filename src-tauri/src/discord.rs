//! Connexion Discord : simple identification (pseudo + avatar), scope « identify ».
//! Le navigateur s'ouvre sur la page officielle de Discord ; la réponse revient sur une adresse locale
//! (http://127.0.0.1:53682/callback). Aucun mot de passe ne passe par FlashRec, et le jeton d'accès
//! n'est pas conservé : seul le profil public est gardé dans %APPDATA%\FlashRec\account.json.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::appdata_dir;

/// Identifiant public de l'application Discord (Developer Portal → OAuth2 → Client ID).
/// Peut aussi être donné par la clé « discord_client_id » des réglages.
pub const CLIENT_ID: &str = "1580206413399990413";
pub const PORT: u16 = 53682;
pub const REDIRECT: &str = "http://127.0.0.1:53682/callback";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Account {
    pub id: String,
    pub username: String,
    pub name: String,
    pub avatar: String, // URL de l'avatar (vide = avatar par défaut)
}

fn account_file() -> std::path::PathBuf {
    appdata_dir().join("account.json")
}

pub fn current() -> Option<Account> {
    std::fs::read_to_string(account_file()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
}

pub fn logout() {
    let _ = std::fs::remove_file(account_file());
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn random_state() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn query_param(q: &str, key: &str) -> Option<String> {
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| {
            let mut out = Vec::new();
            let bytes = v.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' && i + 2 < bytes.len() {
                    if let Ok(x) = u8::from_str_radix(&v[i + 1..i + 3], 16) {
                        out.push(x);
                        i += 3;
                        continue;
                    }
                }
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
            String::from_utf8_lossy(&out).to_string()
        })
    })
}

const PAGE: &str = r#"<!doctype html><html lang="fr"><meta charset="utf-8"><title>FlashRec</title>
<style>body{background:#060608;color:#ededf2;font-family:Segoe UI,sans-serif;display:grid;place-items:center;height:100vh;margin:0}
div{text-align:center}h1{font-size:22px}p{color:#8c8c98}</style><div><h1 id="t">Connexion à FlashRec…</h1><p id="p"></p></div>
<script>
const h = new URLSearchParams(location.hash.slice(1)), q = new URLSearchParams(location.search);
const t = document.getElementById("t"), p = document.getElementById("p");
if (h.get("access_token")) {
  fetch("/token?" + h.toString()).then(r => r.text()).then(x => {
    if (x === "ok") { t.textContent = "Connecté à FlashRec ✓"; p.textContent = "Tu peux fermer cet onglet et revenir dans FlashRec."; }
    else { t.textContent = "Connexion impossible"; p.textContent = x; }
  });
} else {
  t.textContent = "Connexion annulée";
  p.textContent = q.get("error_description") || h.get("error_description") || "Tu peux fermer cet onglet.";
  fetch("/cancel");
}
history.replaceState(null, "", "/callback");
</script></html>"#;

fn respond(mut s: &TcpStream, ctype: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn fetch_profile(token: &str) -> Result<Account, String> {
    #[derive(Deserialize)]
    struct Me {
        id: String,
        username: String,
        global_name: Option<String>,
        avatar: Option<String>,
    }
    let me: Me = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("FlashRec (desktop app)")
        .build()
        .map_err(|e| e.to_string())?
        .get("https://discord.com/api/v10/users/@me")
        .bearer_auth(token)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Discord ne répond pas : {e}"))?
        .json()
        .map_err(|e| e.to_string())?;
    let avatar = me
        .avatar
        .map(|a| format!("https://cdn.discordapp.com/avatars/{}/{a}.{}?size=128", me.id, if a.starts_with("a_") { "gif" } else { "png" }))
        .unwrap_or_default();
    Ok(Account { name: me.global_name.unwrap_or_else(|| me.username.clone()), id: me.id, username: me.username, avatar })
}

/// Ouvre la page Discord et attend la réponse (3 minutes au plus).
pub fn login(client_id: &str, open_url: impl Fn(&str)) -> Result<Account, String> {
    if client_id.is_empty() {
        return Err("La connexion Discord n'est pas encore configurée (identifiant d'application manquant).".into());
    }
    let listener = TcpListener::bind(("127.0.0.1", PORT)).map_err(|_| "Une connexion est déjà en cours (port local occupé).".to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let state = random_state();
    let url = format!(
        "https://discord.com/oauth2/authorize?client_id={}&response_type=token&scope=identify&prompt=none&redirect_uri={}&state={state}",
        enc(client_id),
        enc(REDIRECT)
    );
    open_url(&url);
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        let (stream, _) = match listener.accept() {
            Ok(x) => x,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        if BufReader::new(&stream).read_line(&mut line).is_err() {
            continue;
        }
        let target = line.split_whitespace().nth(1).unwrap_or("/");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        match path {
            "/callback" => respond(&stream, "text/html", PAGE),
            "/cancel" => {
                respond(&stream, "text/plain", "ok");
                return Err("Connexion annulée.".into());
            }
            "/token" => {
                if query_param(query, "state").as_deref() != Some(state.as_str()) {
                    respond(&stream, "text/plain", "Réponse inattendue, recommence depuis FlashRec.");
                    continue;
                }
                let Some(token) = query_param(query, "access_token") else {
                    respond(&stream, "text/plain", "Réponse incomplète de Discord.");
                    continue;
                };
                return match fetch_profile(&token) {
                    Ok(acc) => {
                        respond(&stream, "text/plain", "ok");
                        let _ = std::fs::write(account_file(), serde_json::to_string_pretty(&acc).unwrap_or_default());
                        Ok(acc)
                    }
                    Err(e) => {
                        respond(&stream, "text/plain", &e);
                        Err(e)
                    }
                };
            }
            _ => respond(&stream, "text/plain", ""),
        }
    }
    Err("Délai dépassé : la connexion n'a pas été terminée dans le navigateur.".into())
}
