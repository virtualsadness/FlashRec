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

/** Fonds fournis avec FlashRec (dessins originaux, dans public/wallpapers). */
export const BUILTIN: { id: string; name: string; cat: string; video?: boolean }[] = [
  { id: "nebuleuse", name: "Nébuleuse", cat: "Animés", video: true },
  { id: "aurore-animee", name: "Aurore boréale", cat: "Animés", video: true },
  { id: "synthwave", name: "Rétro néon", cat: "Néon" },
  { id: "vagues", name: "Vagues lumineuses", cat: "Néon" },
  { id: "lignes-rouges", name: "Lignes rouges", cat: "Abstrait" },
  { id: "bokeh", name: "Lumières floues", cat: "Abstrait" },
  { id: "galaxie", name: "Galaxie", cat: "Espace" },
  { id: "aurore", name: "Nuit polaire", cat: "Nature" },
  { id: "montagnes", name: "Crépuscule", cat: "Nature" },
  { id: "ocean", name: "Océan profond", cat: "Nature" },
  { id: "sakura", name: "Pétales", cat: "Nature" },
  { id: "ville", name: "Ville la nuit", cat: "Ville" },
];
const CATS = ["Tout", "Animés", "Néon", "Abstrait", "Espace", "Nature", "Ville"];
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
  if (v.startsWith("builtin:")) return `/wallpapers/${v.slice(8)}.jpg`;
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
    <div class="pz-bar">
      <div class="tabs"><button class="tab on" data-tab="discover">Découvrir</button><button class="tab" data-tab="mine">Mes fonds d'écran</button></div>
      <span class="grow"></span>
      <div class="search">${icon("search", 16)}<input id="pz-search" placeholder="Rechercher un fond d'écran"></div>
      <button class="btn" id="pz-import" style="margin:0">${icon("plus", 15)}<span>Importer une image ou une vidéo</span></button>
    </div>
    <div class="pz-filters">
      <div class="chips" id="pz-cats" style="margin:0"></div>
      <span class="grow"></span>
      <select id="pz-type"><option value="all">Tous les types</option><option value="img">Images fixes</option><option value="vid">Vidéos</option></select>
    </div>
    <div class="pz-grid" id="pz-grid"></div>
  </div>`;
}

export function initPerso(ctx: Ctx) {
  const { cfg } = ctx;
  const $ = <T extends HTMLElement = HTMLElement>(s: string) => document.querySelector(s) as T;
  let tab = "discover", cat = "Tout", mine: string[] = [];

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

  // ---- onglets, filtres, recherche
  document.querySelectorAll<HTMLButtonElement>(".pz-bar .tab").forEach((b) => (b.onclick = async () => {
    tab = b.dataset.tab!;
    document.querySelectorAll(".pz-bar .tab").forEach((x) => x.classList.toggle("on", x === b));
    if (tab === "mine") await loadMine();
    render();
  }));
  const cats = $("#pz-cats");
  for (const c of CATS) {
    const b = document.createElement("button");
    b.className = "chip" + (c === cat ? " on" : "");
    b.textContent = c;
    b.onclick = () => { cat = c; cats.querySelectorAll(".chip").forEach((x) => x.classList.toggle("on", x === b)); render(); };
    cats.append(b);
  }
  $<HTMLInputElement>("#pz-search").oninput = render;
  $<HTMLSelectElement>("#pz-type").onchange = render;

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
    const type = $<HTMLSelectElement>("#pz-type").value;
    cats.style.display = tab === "discover" ? "" : "none";
    let items: { v: string; name: string; cat: string }[] =
      tab === "discover"
        ? BUILTIN.filter((b) => cat === "Tout" || b.cat === cat).map((b) => ({ v: "builtin:" + b.id, name: b.name, cat: b.cat }))
        : mine.map((p) => ({ v: p, name: fileName(p), cat: isVideo(p) ? "Vidéo importée" : "Image importée" }));
    items = items.filter((i) => (!q || i.name.toLowerCase().includes(q)) &&
      (type === "all" || (type === "vid") === isVideo(i.v)));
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
          <span class="pz-badge">${isVideo(it.v) ? icon("play", 11) + "Vidéo" : "Image fixe"}</span>
          ${used ? `<span class="pz-used">${icon("check", 12)}Utilisé</span>` : ""}
        </div>
        <div class="pz-name"><b></b>${used ? "<span>Appliqué</span>" : ""}</div>
        <div class="pz-cat"></div>`;
      (card.querySelector(".pz-name b") as HTMLElement).textContent = it.name;
      (card.querySelector(".pz-cat") as HTMLElement).textContent = it.cat;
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
  render();
  return { refresh: () => { refreshCurrent(); render(); } };
}
