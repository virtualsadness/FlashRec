# FlashRec 2 — réécriture en Rust (Tauri 2)

## Pourquoi
La version Python marche, mais pour une appli publique :
- démarrage lent (~2 s), 120–180 Mo de RAM au repos, .exe de 150 Mo+ souvent signalé par les antivirus ;
- pas de vraies mises à jour automatiques.

Rust + Tauri :
- démarrage < 0,5 s, moteur ~15 Mo de RAM (+ WebView2 quand la fenêtre est ouverte, libérée quand elle est fermée) ;
- installeur ~10 Mo + FFmpeg ;
- mises à jour signées intégrées.

Le gros du travail (encodage vidéo) reste fait par FFmpeg + la carte graphique, comme aujourd'hui.

## Découpage

```
FlashRec-rs/
  src-tauri/            moteur (Rust)
    src/
      main.rs           démarrage, icône de notification, instance unique, fenêtre sans barre Windows
      config.rs         réglages (JSON dans %APPDATA%\FlashRec), mêmes clés que la v1 (import automatique)
      recorder.rs       FFmpeg en continu (ddagrab / gfxcapture -> NVENC) en segments de 2 s, bascule appli <-> écran
      audio/
        process_loopback.rs  une piste par appli (WASAPI process loopback, crate `windows`)
        mic.rs              micro (WASAPI)
        ring.rs             tampons circulaires en mémoire
      clip.rs           assemblage des N dernières secondes -> MP4 (vidéo copiée, une piste audio par source)
      screenshot.rs     capture PNG + presse-papiers
      hotkeys.rs        touches globales (RegisterHotKey)
      library.rs        clips, dossiers, miniatures, index
      editor.rs         sauvegarde des découpes / volumes (FFmpeg)
      exporter.rs       compression sous la limite Discord (2 passes NVENC / x264), HQ, max, perso
      wincapture.rs     liste des applis ouvertes, fenêtre d'une appli (FiveM toutes versions)
      job.rs            Job Object : FFmpeg s'arrête si FlashRec s'arrête
      discord_auth.rs   connexion Discord (OAuth2 + PKCE, scope `identify`)
      updater.rs        mises à jour (tauri-plugin-updater + GitHub Releases)
  ui/                   interface (HTML/CSS/TypeScript, sans framework lourd)
    themes.css          les 8 thèmes (rouge, sakura, violet, océan, émeraude, or, cyber, glace)
    particles.ts        fond animé (canvas), figé quand la fenêtre n'est pas active
    pages/              Mes clips, Exports, Réglages, Éditeur
  ffmpeg/               ffmpeg.exe fourni avec l'installeur
```

## Choix importants
- **Codec par défaut : H.264 (NVENC)** pour la version publique, car il est lisible partout :
  Discord, navigateurs, éditeur intégré sans extension.
  - HEVC reste disponible dans Réglages (fichiers ~30 % plus petits). Il faut alors l'extension HEVC de Windows,
    que l'appli détecte et signale.
  - Sans carte NVIDIA, repli automatique sur AMD AMF, Intel QSV ou le processeur (x264).
- **Connexion Discord** : simple identification (pseudo + avatar), aucune restriction d'accès.
  - Il faut créer une application sur https://discord.com/developers/applications.
  - Seul l'identifiant public (Client ID) est mis dans l'appli, rien de secret.
- **Mises à jour** : à chaque version publiée sur GitHub Releases (fichier signé), l'appli propose
  « Mettre à jour » au lancement.
  - La clé de signature reste uniquement sur ton PC.
- **FFmpeg** : on distribue une version LGPL (sans x264/GPL) + NVENC/AMF/QSV, ce qui suffit et reste simple côté licence.
  - Le repli processeur utilise alors openh264 (ou une build GPL si tu publies aussi le code source).

## Ordre de travail
1. Projet Tauri + fenêtre (sans barre Windows, − et ×) + thèmes + particules.
2. Moteur d'enregistrement + touche F9 + clips (parité avec la v1).
3. Son par appli + micro.
4. Bibliothèque (clips, dossiers, glisser-déposer, renommer).
5. Éditeur (découpe, Début/Fin, annuler/rétablir, volumes) + Sauvegarder.
6. Export Discord + presse-papiers ; captures d'écran (F10).
7. Connexion Discord, mises à jour, installeur, première release.
