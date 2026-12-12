//! Envoi d'un clip dans un salon Discord par son « webhook » (lien créé par le staff dans les réglages du salon).
//! Rien d'autre n'est envoyé : le fichier choisi et le message tapé.

use std::path::Path;

const HOSTS: &[&str] = &[
    "https://discord.com/api/webhooks/",
    "https://discordapp.com/api/webhooks/",
    "https://ptb.discord.com/api/webhooks/",
    "https://canary.discord.com/api/webhooks/",
];

/// Lien de salon (clic droit sur le salon → Copier le lien) : (serveur, salon).
pub fn channel(link: &str) -> Option<(String, String)> {
    let u = link.trim().trim_end_matches('/');
    let rest = ["https://discord.com/channels/", "https://ptb.discord.com/channels/", "https://canary.discord.com/channels/", "https://discordapp.com/channels/"]
        .iter()
        .find_map(|h| u.strip_prefix(h))?;
    let mut it = rest.split('/');
    let (g, c) = (it.next()?, it.next()?);
    let digits = |s: &str| !s.is_empty() && s.len() <= 25 && s.bytes().all(|b| b.is_ascii_digit());
    ((g == "@me" || digits(g)) && digits(c)).then(|| (g.to_string(), c.to_string()))
}

pub fn valid(url: &str) -> bool {
    let u = url.trim();
    HOSTS.iter().any(|h| u.starts_with(h) && u.len() > h.len() + 10) && !u.contains(char::is_whitespace)
}

fn part(body: &mut Vec<u8>, boundary: &str, head: &str, data: &[u8]) {
    body.extend_from_slice(format!("--{boundary}\r\n{head}\r\n\r\n").as_bytes());
    body.extend_from_slice(data);
    body.extend_from_slice(b"\r\n");
}

/// Envoie un message (et un fichier s'il y en a un). `limit_mb` : poids maximum accepté avant même d'essayer.
pub fn send(url: &str, file: Option<&Path>, message: &str, limit_mb: f64) -> Result<(), String> {
    let url = url.trim();
    if !valid(url) {
        return Err("Ce lien n'est pas un webhook Discord. Dans Discord : paramètres du salon → Intégrations → Webhooks → Copier l'URL.".into());
    }
    let msg: String = message.chars().take(1900).collect();
    let payload = serde_json::json!({
        "content": msg,
        "username": "FlashRec",
        "avatar_url": "https://raw.githubusercontent.com/virtualsadness/FlashRec-releases/main/logo-violet.png",
        "allowed_mentions": { "parse": [] },
    });
    let mut bytes = rand_hex();
    bytes.insert_str(0, "FlashRec");
    let boundary = bytes;
    let mut body = Vec::new();
    part(&mut body, &boundary, "Content-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json", payload.to_string().as_bytes());
    if let Some(f) = file {
        let size = f.metadata().map_err(|e| e.to_string())?.len();
        if size as f64 > limit_mb * 1_000_000.0 {
            return Err(format!(
                "Le clip fait {:.1} Mo, au-dessus de la limite de {limit_mb:.0} Mo. Utilise « Envoyer sur Discord » pour le compresser, puis envoie la version compressée.",
                size as f64 / 1e6
            ));
        }
        let data = std::fs::read(f).map_err(|e| e.to_string())?;
        let name: String = f
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || "._-()".contains(c) { c } else { '_' })
            .collect();
        part(&mut body, &boundary, &format!("Content-Disposition: form-data; name=\"files[0]\"; filename=\"{name}\"\r\nContent-Type: video/mp4"), &data);
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .user_agent("FlashRec")
        .build()
        .map_err(|e| e.to_string())?;
    let r = client
        .post(format!("{url}{}wait=true", if url.contains('?') { "&" } else { "?" }))
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .send()
        .map_err(|e| format!("Envoi impossible : {e}"))?;
    let st = r.status().as_u16();
    if (200..300).contains(&st) {
        return Ok(());
    }
    Err(match st {
        401 | 403 | 404 => "Ce webhook n'existe plus ou a été supprimé : recopie le lien du salon dans les réglages.".into(),
        413 => "Fichier trop lourd pour ce serveur Discord : baisse la limite d'envoi dans les réglages, puis recompresse le clip.".into(),
        429 => "Discord demande d'attendre un peu avant de renvoyer : réessaie dans une minute.".into(),
        _ => format!("Discord a refusé l'envoi (erreur {st})."),
    })
}

fn rand_hex() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn liens_de_salon() {
        let ok = super::channel("https://discord.com/channels/1575113425456201853/1575209804622987474");
        assert_eq!(ok, Some(("1575113425456201853".into(), "1575209804622987474".into())));
        assert!(super::channel("https://ptb.discord.com/channels/@me/123/").is_some());
        assert!(super::channel("https://discord.com/api/webhooks/1/abc").is_none());
        assert!(super::channel("https://discord.com/channels/12/abc").is_none());
        assert!(super::channel("https://evil.com/channels/1/2").is_none());
        assert!(super::channel("https://discord.com/channels/1/2;calc").is_none());
    }
}
