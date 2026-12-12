//! Compteur d'utilisateurs anonyme, seulement si l'utilisateur l'a accepté (réglage « stats_optin »).
//! FlashRec télécharge un tout petit fichier vide sur la page officielle : GitHub compte les téléchargements.
//! Une fois à l'installation, puis au plus une fois par jour. Aucun identifiant, aucune info sur le PC ou les clips.

use std::sync::Arc;

use crate::config::Config;

const BASE: &str = "https://github.com/virtualsadness/FlashRec-releases/releases/download/stats/";

fn ping(name: &str) -> bool {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("FlashRec")
        .build()
        .and_then(|c| c.get(format!("{BASE}{name}")).send())
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

pub fn start(cfg: Arc<Config>) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(60));
        loop {
            if cfg.get("stats_optin").as_bool() == Some(true) {
                if !cfg.get_bool("stats_install_sent") && ping("installation.txt") {
                    cfg.set("stats_install_sent", true.into());
                }
                let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                if cfg.get_str("stats_last_day") != today && ping("jour.txt") {
                    cfg.set("stats_last_day", today.into());
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(3 * 3600));
        }
    });
}
