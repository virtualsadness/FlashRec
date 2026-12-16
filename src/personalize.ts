// Page « Personnaliser » : bibliothèque de fonds d'écran (intégrés + importés), mode clair / sombre, couleur.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { open as pickFile } from "@tauri-apps/plugin-dialog";
import { icon } from "./icons";
import { menu } from "./library";

type Cfg = Record<string, any>;
interface Ctx {
  cfg: Cfg;
  setCfg: (k: string, v: unknown) => Promise<void>;
  toast: (t: string) => void;
  applyBackground: () => void;
  applyTheme: (name: string) => void;
}

/** Fonds fournis avec FlashRec : public/wallpapers/w001.jpg… (vignettes dans public/wallpapers/t/). */
const BUILTIN_COUNT = 151;
export const BUILTIN: { id: string; name: string; video?: boolean }[] =
  Array.from({ length: BUILTIN_COUNT }, (_, i) => ({ id: `w${String(i + 1).padStart(3, "0")}`, name: `Fond ${i + 1}` }));
/** Un fond fourni qui n'existe plus (ancienne version) compte comme « aucun fond ». */
export const validBg = (v: string) => !v.startsWith("builtin:") || BUILTIN.some((b) => "builtin:" + b.id === v);
const VIDEO_EXT = ["mp4", "webm", "mov", "m4v"];

export const isVideo = (v: string) =>
  v.startsWith("builtin:") ? !!BUILTIN.find((b) => "builtin:" + b.id === v)?.video : VIDEO_EXT.includes(ext(v));
const ext = (p: string) => p.split(".").pop()!.toLowerCase();
const fileName = (p: string) => p.split(/[\\/]/).pop()!.replace(/^\d+_/, "").replace(/\.[^.]+$/, "");

/** URL de la vidéo ou de l'image. */
export function bgUrl(v: string): string {
  if (v.startsWith("builtin:")) {
    const b = BUILTIN.find((x) => "builtin:" + x.id === v);
    return b ? `/wallpapers/${b.id}.${b.video ? "mp4" : "jpg"}` : "";
  }
  return convertFileSrc(v);
}
/** Vignette (image fixe) du fond. */
function thumbUrl(v: string): string {
  if (v.startsWith("builtin:")) return `/wallpapers/t/${v.slice(8)}.jpg`;
  return isVideo(v) ? "" : convertFileSrc(v);
}
export function bgName(v: string): string {
  if (!v) return "Particules animées (par défaut)";
  if (v.startsWith("builtin:")) return BUILTIN.find((b) => "builtin:" + b.id === v)?.name ?? "Fond";
  return fileName(v);
}

export function persoPageHtml() {
  return `
  <div class="page" id="page-perso">
    <div class="kicker">À ton image</div>
    <h1>Trouve ton prochain fond d'écran</h1>
    <div class="sub">Une image ou une vidéo derrière FlashRec · clique sur un fond pour l'appliquer</div>
    <div class="pz-cur">
      <div class="pz-thumb" id="pz-thumb"></div>
      <div class="pz-cur-txt"><small>Fond de FlashRec</small><b id="pz-cur-name"></b></div>
      <div class="pz-vsep"></div>
      <div class="pz-sliders" id="pz-sliders">
        <label><small>Assombrir <span id="pz-dim-v"></span></small><input type="range" id="pz-dim" min="0" max="90" step="5"></label>
        <label><small>Flou <span id="pz-blur-v"></span></small><input type="range" id="pz-blur" min="0" max="20" step="1"></label>
      </div>
      <div class="pz-vsep"></div>
      <div class="seg" id="pz-mode"><button data-mode="dark">${icon("moon", 15)}Sombre</button><button data-mode="light">${icon("sun", 15)}Clair</button></div>
      <span class="grow"></span>
      <button class="btn ghost" id="pz-reset" style="margin:0">Rétablir par défaut</button>
    </div>
    <div class="pz-cur pz-sound">
      <div class="pz-s-ico">${icon("volume", 20)}</div>
      <div class="pz-cur-txt"><small>Son de confirmation</small><b id="pz-snd-name"></b></div>
      <label class="switch"><input type="checkbox" id="pz-snd-on"><span class="track"></span><span>Jouer un son quand un clip est sauvegardé</span></label>
      <div class="pz-vsep"></div>
      <div class="pz-sliders" id="pz-snd-vol-box"><label><small><span>Volume</span> <span id="pz-snd-vol-v"></span></small><input type="range" id="pz-snd-vol" min="0" max="100" step="1"></label></div>
      <span class="grow"></span>
      <button class="btn" id="pz-snd-play" style="margin:0">${icon("play", 15)}<span>Écouter</span></button>
      <button class="btn" id="pz-snd-pick" style="margin:0" title="MP3, WAV, OGG, M4A ou FLAC · 1 Mo maximum · 3 secondes maximum">${icon("plus", 15)}<span>Choisir un son</span></button>
      <div class="pz-s-hint"><span class="small">1 Mo maximum · un son plus long est coupé à 3 secondes</span><button class="linkbtn" id="pz-snd-reset">Remettre le bip</button></div>
    </div>
    <div class="pz-bar">
      <div class="tabs"><button class="tab on" data-tab="discover">Découvrir</button><button class="tab" data-tab="mine">Mes fonds d'écran</button></div>
      <span class="grow"></span>
      <div class="search">${icon("search", 16)}<input id="pz-search" placeholder="Rechercher un fond d'écran"></div>
      <button class="btn" id="pz-import" style="margin:0">${icon("plus", 15)}<span>Importer une image ou une vidéo</span></button>
    </div>
    <div class="pz-grid" id="pz-grid"></div>
  </div>`;
}

/** Durée gardée d'un son choisi (secondes). */
const SOUND_MAX = 3;
/** Décode un fichier audio : 48 kHz stéréo, 3 s au plus, avec un petit fondu quand il est coupé. */
export async function decodeSound(bytes: number[]): Promise<{ pcm: number[]; cut: boolean }> {
  const rate = 48000;
  const b = await new OfflineAudioContext(2, rate, rate).decodeAudioData(new Uint8Array(bytes).buffer);
  const n = Math.min(b.length, SOUND_MAX * rate), cut = b.length > n, fade = rate * 0.15;
  const l = b.getChannelData(0), r = b.getChannelData(b.numberOfChannels > 1 ? 1 : 0);
  const pcm = new Array<number>(n * 2);
  for (let i = 0; i < n; i++) {
    const k = 32767 * (cut ? Math.min(1, (n - i) / fade) : 1);
    pcm[i * 2] = Math.round(Math.max(-1, Math.min(1, l[i])) * k);
    pcm[i * 2 + 1] = Math.round(Math.max(-1, Math.min(1, r[i])) * k);
  }
  return { pcm, cut };
}

export function initPerso(ctx: Ctx) {
  const { cfg } = ctx;
  const $ = <T extends HTMLElement = HTMLElement>(s: string) => document.querySelector(s) as T;
  let tab = "discover", mine: string[] = [];

  const loadMine = async () => { mine = await invoke<string[]>("list_backgrounds"); };

  // ---- carte « fond actuel »
  const dim = $<HTMLInputElement>("#pz-dim"), blur = $<HTMLInputElement>("#pz-blur");
  dim.value = String(cfg.bg_dim ?? 55);
  blur.value = String(cfg.bg_blur ?? 4);
  dim.oninput = () => { cfg.bg_dim = Number(dim.value); ctx.applyBackground(); refreshCurrent(); };
  blur.oninput = () => { cfg.bg_blur = Number(blur.value); ctx.applyBackground(); refreshCurrent(); };
  dim.onchange = () => ctx.setCfg("bg_dim", Number(dim.value));
  blur.onchange = () => ctx.setCfg("bg_blur", Number(blur.value));
  $("#pz-reset").onclick = () => use("");
  document.querySelectorAll<HTMLButtonElement>("#pz-mode button").forEach((b) => (b.onclick = () => setMode(b.dataset.mode!)));

  function refreshCurrent() {
    const v = cfg.bg_image as string;
    const th = $("#pz-thumb");
    const t = v ? thumbUrl(v) : "";
    th.style.backgroundImage = t ? `url("${t}")` : "";
    th.classList.toggle("fx", !v);
    th.innerHTML = v && isVideo(v) && !t ? `<video src="${bgUrl(v)}#t=1" muted preload="metadata"></video>` : "";
    $("#pz-cur-name").textContent = bgName(v);
    $("#pz-sliders").classList.toggle("off", !v);
    $("#pz-dim-v").textContent = `${cfg.bg_dim ?? 55} %`;
    $("#pz-blur-v").textContent = `${cfg.bg_blur ?? 4} px`;
    document.querySelectorAll<HTMLElement>("#pz-mode button").forEach((b) => b.classList.toggle("on", b.dataset.mode === (cfg.mode ?? "dark")));
  }

  async function use(v: string) {
    await ctx.setCfg("bg_image", v);
    ctx.applyBackground();
    refreshCurrent();
    render();
  }

  async function setMode(m: string) {
    await ctx.setCfg("mode", m);
    ctx.applyTheme(cfg.theme);
    refreshCurrent();
  }
  // le bouton de la barre du haut passe aussi par ici
  (window as any).__flashrecSetMode = setMode;

  // ---- son de confirmation
  const sOn = $<HTMLInputElement>("#pz-snd-on"), sVol = $<HTMLInputElement>("#pz-snd-vol");
  function refreshSound() {
    sOn.checked = !!cfg.sound_on_save;
    sVol.value = String(cfg.save_sound_volume ?? 60);
    $("#pz-snd-vol-v").textContent = `${sVol.value} %`;
    $("#pz-snd-name").textContent = cfg.save_sound || "Bip de FlashRec";
    $("#pz-snd-reset").style.display = cfg.save_sound ? "" : "none";
    $("#pz-snd-vol-box").classList.toggle("off", !cfg.sound_on_save);
  }
  sOn.onchange = async () => { await ctx.setCfg("sound_on_save", sOn.checked); refreshSound(); };
  sVol.oninput = () => ($("#pz-snd-vol-v").textContent = `${sVol.value} %`);
  sVol.onchange = async () => { await ctx.setCfg("save_sound_volume", Number(sVol.value)); invoke("play_sound"); };
  $("#pz-snd-play").onclick = () => invoke("play_sound");
  $("#pz-snd-reset").onclick = async () => { await ctx.setCfg("save_sound", ""); refreshSound(); invoke("play_sound"); };
  async function useSound(path: string) {
    let bytes: number[];
    try { bytes = await invoke<number[]>("read_sound", { path }); } catch (e) { ctx.toast(String(e)); return; }
    try {
      const { pcm, cut } = await decodeSound(bytes);
      await invoke("save_sound", { pcm });
      await ctx.setCfg("save_sound", path.split(/[\\/]/).pop()!);
      await ctx.setCfg("sound_on_save", true);
      refreshSound();
      invoke("play_sound");
      ctx.toast(cut ? "Son ajouté, coupé à 3 secondes" : "Son ajouté");
    } catch { ctx.toast("Ce son est vide ou illisible."); }
  }
  (window as any).__flashrecUseSound = useSound; // auto-test
  $("#pz-snd-pick").onclick = async () => {
    const f = await pickFile({ multiple: false, title: "Son de confirmation", filters: [{ name: "Sons", extensions: ["mp3", "wav", "ogg", "m4a", "aac", "flac", "opus", "webm"] }] });
    if (typeof f === "string") useSound(f);
  };

  // ---- onglets, filtres, recherche
  document.querySelectorAll<HTMLButtonElement>(".pz-bar .tab").forEach((b) => (b.onclick = async () => {
    tab = b.dataset.tab!;
    document.querySelectorAll(".pz-bar .tab").forEach((x) => x.classList.toggle("on", x === b));
    if (tab === "mine") await loadMine();
    render();
  }));
  $<HTMLInputElement>("#pz-search").oninput = render;

  $("#pz-import").onclick = async () => {
    const f = await pickFile({
      multiple: false, title: "Image ou vidéo de fond",
      filters: [{ name: "Images et vidéos", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", ...VIDEO_EXT] }],
    });
    if (typeof f !== "string") return;
    try {
      const p = await invoke<string>("import_background", { path: f });
      await loadMine();
      tab = "mine";
      document.querySelectorAll(".pz-bar .tab").forEach((x) => x.classList.toggle("on", (x as HTMLElement).dataset.tab === "mine"));
      await use(p);
      ctx.toast("Fond d'écran ajouté et appliqué");
    } catch (e) { ctx.toast(String(e)); }
  };

  // ---- grille
  function render() {
    const grid = $("#pz-grid");
    const q = $<HTMLInputElement>("#pz-search").value.trim().toLowerCase();
    let items: { v: string; name: string; cat: string }[] =
      tab === "discover"
        ? BUILTIN.map((b) => ({ v: "builtin:" + b.id, name: b.name, cat: "" }))
        : mine.map((p) => ({ v: p, name: fileName(p), cat: isVideo(p) ? "Vidéo importée" : "Image importée" }));
    items = items.filter((i) => !q || i.name.toLowerCase().includes(q) || i.name.replace(/\D/g, "") === q);
    grid.innerHTML = "";
    if (!items.length) {
      grid.innerHTML = `<div class="pz-empty">${tab === "mine" && !mine.length
        ? "Tu n'as pas encore importé de fond.<br>Clique sur « Importer une image ou une vidéo »."
        : "Aucun fond ne correspond."}</div>`;
      return;
    }
    for (const it of items) {
      const used = it.v === cfg.bg_image;
      const card = document.createElement("div");
      card.className = "pz-card" + (used ? " used" : "");
      const t = thumbUrl(it.v);
      card.innerHTML = `
        <div class="pz-img" style="${t ? `background-image:url('${t}')` : ""}">
          ${!t ? `<video src="${bgUrl(it.v)}#t=1" muted preload="metadata"></video>` : ""}
          ${isVideo(it.v) ? `<span class="pz-badge">${icon("play", 11)}Vidéo</span>` : ""}
          ${used ? `<span class="pz-used">${icon("check", 12)}Utilisé</span>` : ""}
        </div>
`;
      // aperçu animé au survol pour les vidéos
      if (isVideo(it.v)) {
        const img = card.querySelector(".pz-img") as HTMLElement;
        card.onmouseenter = () => {
          if (img.querySelector("video.live")) return;
          const v = document.createElement("video");
          v.className = "live"; v.src = bgUrl(it.v); v.muted = true; v.loop = true; v.autoplay = true;
          img.prepend(v);
        };
        card.onmouseleave = () => img.querySelector("video.live")?.remove();
      }
      card.onclick = () => use(it.v);
      if (tab === "mine") {
        card.oncontextmenu = (e) => {
          e.preventDefault();
          menu(e.clientX, e.clientY, [
            ["check", "Appliquer", () => use(it.v)],
            ["trash", "Retirer de mes fonds", async () => {
              await invoke("delete_background", { path: it.v });
              if (cfg.bg_image === it.v) await use("");
              await loadMine();
              render();
            }],
          ]);
        };
      }
      grid.append(card);
    }
  }

  refreshCurrent();
  refreshSound();
  render();
  return { refresh: () => { refreshCurrent(); refreshSound(); render(); } };
}
