// Éditeur dans la fenêtre principale : lecture, découpe, son par piste, sauvegarde, envoi Discord.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { icon } from "./icons";
import { tr } from "./i18n";

type Info = { duration: number; width: number; height: number; fps: number; tracks: string[]; size: number; mtime: number };
type Plan = { mode: string; dur: number; text: string };
type TrackState = { vol: number; muted: boolean };
/** Zone floue : x, y, largeur, hauteur (0 à 1), puis début et fin en secondes du clip. */
/** Zone floue : x, y, largeur, hauteur (0 à 1), début, fin (s), force (0 à 1, 1 = texte illisible). */
type Box = [number, number, number, number, number, number, number];
type Slow = { a: number; b: number; k: number };
type Zoom = { a: number; b: number; z: number; cx: number; cy: number };
type Motion = { a: number; b: number; strength: number };
/** Effets : zones floues, un ralenti et un zoom, chacun avec son début et sa fin (blocs sur la frise). */
type Fx = { blur: Box[]; slow: Slow | null; zoom: Zoom | null; motion: Motion | null };
type One = "slow" | "zoom" | "motion";
type Sel = { kind: "blur"; i: number } | { kind: One } | null;
type Blk = { kind: "blur" | One; i: number; a: number; b: number; label: string; color: string };
const noFx = (): Fx => ({ blur: [], slow: null, zoom: null, motion: null });
const copyFx = (f: Fx): Fx => ({ blur: f.blur.map((b) => [...b] as Box), slow: f.slow && { ...f.slow }, zoom: f.zoom && { ...f.zoom }, motion: f.motion && { ...f.motion } });
const pctOf = (v: number) => `${Math.round(v * 100)} %`;
const fmtX2 = (v: number) => "×" + v.toFixed(2).replace(/0$/, "").replace(".", ",");
const FX_ROW = 22;
type Snap = { tin: number; tout: number; tracks: TrackState[]; fx: Fx };
const fmtX = (v: number) => "×" + String(v).replace(".", ",");

export type EditorCtx = {
  toast: (t: string, ms?: number) => void;
  cfg: () => Record<string, any>;
  setCfg: (k: string, v: unknown) => Promise<void>;
  onClose: () => void;
  onChanged: () => void; // bibliothèque / exports à rafraîchir
  openClip?: (path: string) => void; // ouvre un clip dans le lecteur
};

/** Niveau de la carte graphique (pour estimer la durée de l'amélioration IA). */
let pcTier = "";
invoke<{ hw: { tier: string } }>("pc_analysis").then((a) => (pcTier = a.hw.tier)).catch(() => {});
const fmtMin = (s: number) => (s < 60 ? "< 1 min" : `≈ ${Math.round(s / 60)} min`);

const RULER_H = 22, FRAMES_H = 46, LANE_H = 40;
const COLORS: Record<string, string> = { FiveM: "#ff9a3c", "GTA V": "#ff9a3c", Discord: "#7983f5", Micro: "#3ddc84", "Son du PC": "#5cc8ff" };
const PALETTE = ["#f5c542", "#e66bd5", "#4fd1c5", "#f78c6b", "#a3e635"];
const trackColor = (n: string, i: number) => COLORS[n] ?? PALETTE[i % PALETTE.length];
const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
const fmtTime = (s: number) => {
  s = Math.max(0, s);
  const m = Math.floor(s / 60), r = s - m * 60;
  return `${String(m).padStart(2, "0")}:${r.toFixed(1).padStart(4, "0")}`;
};

let ctx: EditorCtx;
let ed: Editor | null = null;

export const editorOpen = () => !!ed;
export const isRecipe = (p: string) => /\.flashrec$/i.test(p);
type Recipe = { v?: number; source?: string; t_in: number; t_out: number; volumes: number[]; effects: any };

/** Met un clip à la corbeille. S'il sert à des montages : les garder en vraies vidéos, ou tout supprimer. */
export async function trashClip(path: string): Promise<boolean> {
  const deps = isRecipe(path) ? [] : await invoke<string[]>("clip_dependents", { path }).catch(() => [] as string[]);
  if (deps.length) {
    const c = await dialog("Ce clip sert à des montages",
      `<span>Montages qui utilisent ce clip :</span> <b>${deps.length}</b><br><br><span>Sans l'original, ils ne peuvent plus être lus. Tu peux les transformer en vraies vidéos avant (ils prendront alors de la place), ou tout mettre à la corbeille.</span>`,
      [["bake", "Garder les montages en vidéos", true], ["all", "Tout mettre à la corbeille"], ["cancel", "Annuler"]]);
    if (c !== "bake" && c !== "all") return false;
    if (c === "bake") {
      ctx.toast("Création des vidéos des montages…", 10000);
      for (const d of deps) {
        try { await invoke("bake_recipe", { path: d }); }
        catch (e) { dialog("Impossible", esc(String(e)), [["ok", "OK", true]]); return false; }
      }
    } else for (const d of deps) await invoke("delete_clip", { path: d });
  }
  return invoke<boolean>("delete_clip", { path });
}
export const _ed = () => ed as any;
export async function openEditor(path: string) {
  if (ed && !(await ed.confirmLeave())) return;
  ed?.destroy();
  ed = new Editor(path);
}
export async function closeEditor(): Promise<boolean> {
  if (!ed) return true;
  if (!(await ed.confirmLeave())) return false;
  ed.destroy();
  ed = null;
  return true;
}
/** Envoie un fichier dans le salon Discord choisi dans les réglages, avec un message facultatif. */
/** Lien d'un salon (clic droit sur le salon → Copier le lien), pas un webhook. */
export const isChannelLink = (v: string) => /^https:\/\/(ptb\.|canary\.)?discord(app)?\.com\/channels\/(\d+|@me)\/\d+\/?$/.test(v.trim());

/** Copie le clip et ouvre le salon choisi dans Discord : il ne reste qu'à faire Ctrl+V puis Entrée. */
export async function openChannelWith(path: string, toast: (t: string, ms?: number) => void) {
  try {
    if (!(await invoke<boolean>("copy_clip", { path }))) { toast("Copie impossible"); return; }
    await invoke("open_discord_channel", { link: ctx.cfg().discord_webhook });
    toast("Salon ouvert dans Discord : fais Ctrl+V puis Entrée", 6000);
  } catch (e) { dialog("Envoi impossible", esc(String(e)), [["ok", "OK", true]]); }
}

export async function sendToChannel(path: string, toast: (t: string, ms?: number) => void) {
  if (isChannelLink(ctx.cfg().discord_webhook ?? "")) return openChannelWith(path, toast);
  const name = path.split("\\").pop()!;
  const p = dialog("Envoyer dans le salon Discord", `<div class="small" style="margin-bottom:8px">${esc(name)}</div>
    <textarea id="wh-msg" rows="4" maxlength="1900" placeholder="Message (facultatif) : ID du joueur, motif, ce qu'il faut regarder…"></textarea>`,
    [["cancel", "Annuler"], ["send", "Envoyer", true]]);
  const ta = document.querySelector<HTMLTextAreaElement>("#wh-msg")!;
  let msg = "";
  ta.oninput = () => (msg = ta.value);
  ta.onkeydown = (e) => e.stopPropagation();
  setTimeout(() => ta.focus(), 30);
  if ((await p) !== "send") return;
  toast("Envoi dans le salon Discord…", 60000);
  try {
    await invoke("send_webhook", { path, message: msg.trim() });
    toast("Envoyé dans le salon Discord");
  } catch (e) {

    dialog("Envoi impossible", esc(String(e)), [["ok", "OK", true]]);
  }
}

export function initEditor(c: EditorCtx) {
  ctx = c;
  listen<{ pct: number; text: string }>("job-progress", (e) => ed?.progress(e.payload.pct, e.payload.text));
}

// ------------------------------------------------------------------ petite fenêtre de choix
export function dialog(title: string, body: string, buttons: [string, string, boolean?][]): Promise<string> {
  return new Promise((resolve) => {
    const bg = document.createElement("div");
    bg.className = "modal-bg";
    bg.innerHTML = `<div class="modal"><h2>${title}</h2><div class="mbody">${body}</div><div class="mbtns"></div></div>`;
    const row = bg.querySelector(".mbtns")!;
    for (const [id, label, primary] of buttons) {
      const b = document.createElement("button");
      b.className = "btn" + (primary ? " primary" : "");
      b.textContent = label;
      b.onclick = () => { bg.remove(); resolve(id); };
      row.append(b);
    }
    bg.onkeydown = (e) => { if (e.key === "Escape") { e.stopPropagation(); bg.remove(); resolve("cancel"); } };
    document.body.append(bg);
    (row.querySelector(".primary") as HTMLElement | null)?.focus();
    bg.tabIndex = -1;
  });
}

// ------------------------------------------------------------------ éditeur
class Editor {
  path: string;
  info!: Info;
  root: HTMLElement;
  video!: HTMLVideoElement;
  canvas!: HTMLCanvasElement;
  dur = 0;
  tin = 0;
  tout = 0;
  tracks: TrackState[] = [];
  names: string[] = [];
  peaks: Float32Array[] = [];
  frames: HTMLImageElement[] = [];
  audio: AudioContext | null = null;
  buffers: AudioBuffer[] = [];
  gains: GainNode[] = [];
  sources: AudioBufferSourceNode[] = [];
  audioStart = 0; // position vidéo quand le son a démarré
  audioT0 = 0; // horloge audio à ce moment
  undoStack: Snap[] = [];
  redoStack: Snap[] = [];
  last!: Snap;
  busy = false;
  closed = false;
  timers: number[] = [];
  keyHandler: (e: KeyboardEvent) => void;
  drag: null | "in" | "out" | "head" = null;
  planTimer = 0;
  fx: Fx = noFx();
  /** bloc d'effet choisi sur la frise */
  sel: Sel = null;
  /** zoom de la frise (1 = tout le clip) et début de la partie visible (s) */
  tz = 1;
  t0 = 0;
  tlDrag: null | { kind: string; i: number; edge: "a" | "b" | "move"; off: number; len: number } = null;

  /** montage sans copie : son fichier recette (this.path = l'original lu) */
  recipePath: string | null = null;
  recipe: Recipe | null = null;
  savedSnap = "";

  constructor(path: string) {
    if (isRecipe(path)) this.recipePath = path;
    this.path = path;
    this.root = document.querySelector("#page-editor")!;
    this.root.innerHTML = `<div class="ed-loading">${icon("film", 28)}<span>Ouverture du clip…</span></div>`;
    document.body.classList.add("editing");
    this.keyHandler = (e) => this.onKey(e);
    addEventListener("keydown", this.keyHandler, true);
    this.load();
  }

  async load() {
    try {
      if (this.recipePath) {
        const r = await invoke<{ recipe: Recipe; src: string }>("read_recipe", { path: this.recipePath });
        this.path = r.src;
        this.recipe = r.recipe;
      }
      const d = await invoke<{ info: Info; audio: string[] }>("editor_open", { path: this.path });
      if (this.closed) return;
      this.info = d.info;
      this.names = d.info.tracks;
      this.dur = this.tout = d.info.duration;
      this.tin = 0;
      this.fx = noFx();
      this.tracks = this.names.map((n) => ({ vol: 100, muted: false && n === "" }));
      if (this.recipe) this.applyRecipe(this.recipe);
      this.build();
      this.last = this.snapshot();
      this.savedSnap = JSON.stringify(this.last);
      this.loadAudio(d.audio);
      invoke<string[]>("editor_frames", { path: this.path, duration: this.dur }).then((fs) => {
        if (this.closed) return;
        this.frames = fs.map((f) => { const im = new Image(); im.src = convertFileSrc(f); im.onload = () => this.draw(); return im; });
      });
    } catch (e) {
      this.root.innerHTML = `<div class="ed-loading">Impossible d'ouvrir ce clip : ${esc(String(e))}<button class="btn" id="ed-back2">Revenir</button></div>`;
      (this.root.querySelector("#ed-back2") as HTMLElement).onclick = () => closeEditor().then((ok) => ok && ctx.onClose());
    }
  }

  // ---------------------------------------------------------------- interface
  build() {
    const cfg = ctx.cfg();
    this.root.innerHTML = `
      <div class="ed">
        <div class="ed-left">
          <div class="ed-top">
            <button class="btn ghost" id="ed-back" title="Revenir aux clips (Échap)">${icon("back", 18)}<span>Clips</span></button>
            <div class="ed-titles"><div class="ed-title" id="ed-title" title="Double-clic pour renommer"></div><div class="sub" id="ed-sub"></div></div>
            <div class="toolgroup">
              <button class="iconbtn" id="ed-ren" title="Renommer (F2 ou double-clic sur le titre)">${icon("edit", 18)}</button>
              <button class="iconbtn" id="ed-dir" title="Afficher dans l'explorateur">${icon("folder", 18)}</button>
              <button class="iconbtn danger" id="ed-del" title="Mettre le clip à la corbeille">${icon("trash", 18)}</button>
            </div>
            <button class="btn primary" id="ed-save" title="Enregistrer la découpe et les réglages de son dans le clip (Ctrl+S)" disabled>${icon("check", 16)}<span>Sauvegarder</span></button>
          </div>
          <div class="ed-video" id="ed-vbox"><div class="ed-stage" id="ed-stage"><video id="ed-video" preload="auto" muted playsinline></video><canvas class="ed-mb" id="ed-mb"></canvas><div class="ed-ov" id="ed-ov"></div></div>
            <div class="fs-bar">
              <button class="playbtn" id="fs-play" title="Lecture / pause (Espace)">${icon("play", 20)}</button>
              <span class="ed-time" id="fs-time"></span>
              <div class="fs-seek" id="fs-seek"><div class="fs-sel" id="fs-sel"></div><div class="fs-head" id="fs-head"></div></div>
              <button class="iconbtn" id="fs-in" title="Début ici (I)">${icon("markin", 20)}</button>
              <button class="iconbtn" id="fs-out" title="Fin ici (O)">${icon("markout", 20)}</button>
              <button class="iconbtn" id="fs-exit" title="Quitter le plein écran (Échap ou F)">${icon("shrink", 20)}</button>
            </div></div>
          <div class="ed-transport">
            <button class="playbtn" id="ed-play" title="Lecture / pause (Espace)">${icon("play", 20)}</button>
            <span class="ed-time" id="ed-time">00:00.0 / 00:00.0</span>
            <span class="sub" id="ed-sel" style="margin:0"></span>
            <div class="grow"></div>
            <div class="toolgroup">
              <button class="iconbtn" id="ed-undo" title="Annuler (Ctrl+Z)">${icon("undo", 18)}</button>
              <button class="iconbtn" id="ed-redo" title="Rétablir (Ctrl+Y)">${icon("redo", 18)}</button>
              <span class="vsep"></span>
              <button class="txtbtn" id="ed-in" title="Le clip commence à la tête de lecture (I)">${icon("markin", 18)}<span>Début</span></button>
              <button class="txtbtn" id="ed-out" title="Le clip s'arrête à la tête de lecture (O)">${icon("markout", 18)}<span>Fin</span></button>
              <span class="vsep"></span>
              <button class="iconbtn" id="ed-reset" title="Tout garder (annule la découpe)">${icon("reset", 18)}</button>
              <button class="iconbtn toggle" id="ed-loop" title="Lire la sélection en boucle">${icon("loop", 18)}</button>
              <span class="vsep"></span>
              <button class="iconbtn" id="ed-fs" title="Plein écran (F ou double-clic sur la vidéo)">${icon("expand", 18)}</button>
            </div>
          </div>
          <div class="card ed-tl">
            <div class="ed-heads">
              <div class="tl-zoom" style="height:${RULER_H}px">
                <button class="iconbtn" id="tl-zout" title="Dézoomer la frise (Ctrl + molette)">−</button>
                <button class="iconbtn" id="tl-zin" title="Zoomer la frise (Ctrl + molette)">+</button></div>
              <div class="ed-vhead" id="ed-fxhead">${icon("blur", 16)}<b>Effets</b></div>
              <div class="ed-vhead" style="height:${FRAMES_H + 6}px">${icon("film", 16)}<b>Vidéo</b></div>
              <div id="ed-tracks"></div>
              <div class="small" id="ed-aload">${this.names.length ? "Chargement des pistes audio…" : "Ce clip n'a pas de son"}</div>
            </div>
            <canvas id="ed-canvas"></canvas>
          </div>
        </div>
        <div class="ed-right">
          <div class="card">
            <h2>Envoyer</h2><div class="sep"></div>
            <button class="discord" id="ed-discord" title="Compresse sous la limite Discord puis copie le fichier : Ctrl+V dans Discord (Ctrl+E)">${icon("discord", 20)}<span id="ed-dlabel"></span></button>
            <div class="sub" id="ed-est" style="margin:8px 0 10px"></div>
            <div class="row" style="min-height:40px"><label style="width:70px">Priorité</label><select id="ed-prio">
              <option value="sharp">Netteté (lire pseudos / détails)</option><option value="smooth">Fluidité (60 i/s)</option></select></div>
            <label class="switch" style="margin:6px 0 4px" title="Filtre CAS (AMD FidelityFX) : image plus nette, utile après compression">
              <input type="checkbox" id="ed-sharp"><span class="track"></span><span>Améliorer la netteté</span></label>
            <label class="switch" id="ed-av1w" style="margin:2px 0 4px;display:none" title="Format AV1 : image plus nette et 60 i/s dans la même taille. Lu par Discord sur PC et les téléphones récents ; certains vieux téléphones ne le lisent pas.">
              <input type="checkbox" id="ed-av1"><span class="track"></span><span>Format AV1 (plus net, 60 i/s)</span></label>
            <div class="sep" style="margin:12px 0"></div>
            <button class="big" data-preset="hq"><b>Haute qualité</b><span>H.264, poids libre</span></button>
            <button class="big" data-preset="max"><b>Qualité maximale</b><span>très lourd</span></button>
            <button class="big" data-preset="custom"><b>Personnalisé…</b><span>poids, résolution, images/s</span></button>
            <button class="big ai" id="ed-ai" style="display:none" title="Real-ESRGAN : l'IA redessine chaque image en 4K (texte, pseudos, détails plus nets)"><b>${icon("starfill", 14)} <span>Amélioration IA (4K)</span></b><span id="ed-aisub"></span></button>
            <div class="small" id="ed-mix" style="margin-top:8px"></div>
            <div id="ed-prog" style="display:none">
              <div class="bar"><div id="ed-bar"></div></div>
              <div class="row" style="min-height:34px"><span class="sub" id="ed-ptext" style="margin:0;flex:1"></span>
                <button class="btn ghost" id="ed-cancel" style="margin:0">Annuler</button></div>
            </div>
            <div id="ed-result" style="display:none">
              <div class="result">${icon("film", 22)}<div><b id="ed-rname"></b><div class="small" id="ed-rsub"></div></div></div>
              <div class="row" style="min-height:44px;gap:8px">
                <button class="btn" id="ed-rcopy" style="margin:0">${icon("copy", 16)}<span>Copier</span></button>
                <button class="btn" id="ed-rshow" style="margin:0">${icon("folder", 16)}<span>Afficher</span></button>
                <button class="btn" id="ed-rsend" style="margin:0;display:none" title="Envoyer ce fichier dans le salon Discord choisi dans les réglages">${icon("send", 16)}<span>Salon</span></button></div>
            </div>
          </div>
          <div class="card ed-fx">
            <h2>Effets</h2><div class="small">Gardés dans les exports et les montages. Le clip d'origine ne change pas.</div>
            <div class="fx-add">
              <button class="fx-tile" data-add="blur">${icon("blur", 20)}<span>Flou</span></button>
              <button class="fx-tile" data-add="slow">${icon("slow", 20)}<span>Ralenti</span></button>
              <button class="fx-tile" data-add="zoom">${icon("zoom", 20)}<span>Zoom</span></button>
              <button class="fx-tile" data-add="motion">${icon("motion", 20)}<span>Mouvement</span></button>
            </div>
            <div id="fx-props"></div>
          </div>
          <div class="small keys">Espace lecture · I / O début / fin · ← → ±1 s (Maj ±5 s) · , . image par image ·
            Suppr enlever l'effet choisi · Ctrl + molette zoomer la frise · F plein écran · Ctrl+Z annuler · Ctrl+E Discord · M couper le micro · Échap retour</div>
        </div>
      </div>`;
    const $ = <T extends HTMLElement = HTMLElement>(s: string) => this.root.querySelector(s) as T;
    this.video = $<HTMLVideoElement>("#ed-video");
    this.canvas = $<HTMLCanvasElement>("#ed-canvas");
    this.setSource();
    this.header();

    $("#ed-back").onclick = () => closeEditor().then((ok) => ok && ctx.onClose());
    $("#ed-ren").onclick = () => this.startRename();
    $("#ed-title").ondblclick = () => this.startRename();
    $("#ed-dir").onclick = () => revealItemInDir(this.recipePath ?? this.path);
    $("#ed-del").onclick = () => this.remove();
    $("#ed-save").onclick = () => this.saveClicked();
    $("#ed-play").onclick = () => this.togglePlay();
    $("#fs-play").onclick = () => this.togglePlay();
    $("#ed-fs").onclick = () => this.toggleFullscreen();
    $("#fs-exit").onclick = () => this.toggleFullscreen();
    $("#fs-in").onclick = () => this.markIn();
    $("#fs-out").onclick = () => this.markOut();
    this.video.ondblclick = () => this.toggleFullscreen();
    this.video.onclick = (e) => {
      if (this.fullscreen) return this.togglePlay();
      const z = this.fx.zoom;
      if (z && this.sel?.kind === "zoom") {
        const r = $("#ed-ov").getBoundingClientRect();
        z.cx = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
        z.cy = Math.max(0, Math.min(1, (e.clientY - r.top) / r.height));
        this.commit(); this.fxChanged();
      } else if (this.sel) { this.sel = null; this.fxChanged(); }
    };
    this.root.querySelectorAll<HTMLElement>(".fx-tile").forEach((b) => (b.onclick = () => this.addFx(b.dataset.add as "blur" | One)));
    $("#tl-zin").onclick = () => this.zoomTl(1.6);
    $("#tl-zout").onclick = () => this.zoomTl(1 / 1.6);
    new ResizeObserver(() => this.layoutOverlay()).observe($("#ed-vbox"));
    this.video.addEventListener("loadedmetadata", () => this.layoutOverlay());
    const seekBar = $("#fs-seek");
    seekBar.onmousedown = (e) => {
      const r = seekBar.getBoundingClientRect();
      const mv = (ev: MouseEvent) => this.seek(((ev.clientX - r.left) / r.width) * this.dur);
      const up = () => { removeEventListener("mousemove", mv); removeEventListener("mouseup", up); };
      addEventListener("mousemove", mv);
      addEventListener("mouseup", up);
      mv(e);
    };
    $("#ed-vbox").onmousemove = () => this.wakeBar();
    $("#ed-undo").onclick = () => this.undo();
    $("#ed-redo").onclick = () => this.redo();
    $("#ed-in").onclick = () => this.markIn();
    $("#ed-out").onclick = () => this.markOut();
    $("#ed-reset").onclick = () => { this.tin = 0; this.tout = this.dur; this.commit(); this.changed(); };
    const loop = $("#ed-loop");
    loop.classList.toggle("on", cfg.editor_loop !== false);
    loop.onclick = () => { loop.classList.toggle("on"); ctx.setCfg("editor_loop", loop.classList.contains("on")); };
    const prio = $<HTMLSelectElement>("#ed-prio");
    prio.value = cfg.discord_priority === "smooth" ? "smooth" : "sharp";
    prio.onchange = () => { ctx.setCfg("discord_priority", prio.value); this.updatePlan(); };
    const sharp = $<HTMLInputElement>("#ed-sharp");
    sharp.checked = !!cfg.sharpen;
    sharp.onchange = () => { ctx.setCfg("sharpen", sharp.checked); this.updatePlan(); };
    const av1 = $<HTMLInputElement>("#ed-av1");
    av1.checked = !!cfg.discord_av1;
    av1.onchange = () => { ctx.setCfg("discord_av1", av1.checked); this.updatePlan(); };
    invoke<boolean>("av1_supported").then((ok) => { $("#ed-av1w").style.display = ok ? "" : "none"; }).catch(() => {});
    $("#ed-discord").onclick = () => this.export("discord");
    $("#ed-ai").onclick = () => this.aiEnhance();
    this.root.querySelectorAll<HTMLElement>(".big[data-preset]").forEach((b) => (b.onclick = () => (b.dataset.preset === "custom" ? this.exportCustom() : this.export(b.dataset.preset!))));
    $("#ed-cancel").onclick = () => invoke("cancel_job");

    // pistes
    const box = $("#ed-tracks");
    this.names.forEach((n, i) => {
      const h = document.createElement("div");
      h.className = "thead";
      h.style.height = `${LANE_H}px`;
      h.innerHTML = `<span class="dot" style="background:${trackColor(n, i)}"></span><b title="${esc(n)}">${esc(n)}</b>
        <input type="range" min="0" max="200" step="5" value="100" title="Volume de la piste (100 % = d'origine)">
        <span class="pct">100 %</span><button class="mute" title="Couper cette piste">${icon("volume", 16)}</button>`;
      const r = h.querySelector("input")!, pct = h.querySelector(".pct")!, m = h.querySelector<HTMLButtonElement>(".mute")!;
      r.oninput = () => { this.tracks[i].vol = Number(r.value); pct.textContent = `${r.value} %`; this.volumesChanged(); };
      r.onchange = () => this.commit();
      r.ondblclick = () => { r.value = "100"; r.dispatchEvent(new Event("input")); this.commit(); };
      m.onclick = () => { this.tracks[i].muted = !this.tracks[i].muted; this.volumesChanged(); this.commit(); };
      box.append(h);
    });

    // lecture
    this.video.ontimeupdate = () => this.onPos();
    this.video.onplay = () => { $("#ed-play").innerHTML = $("#fs-play").innerHTML = icon("pause", 20); this.wakeBar(); this.syncAudio(true); this.tick(); };
    this.video.onpause = () => { $("#ed-play").innerHTML = $("#fs-play").innerHTML = icon("play", 20); this.wakeBar(); this.stopAudio(); this.draw(); };
    this.video.onseeked = () => { if (!this.video.paused) this.syncAudio(true); this.mbFresh = true; this.onPos(); };
    if ("requestVideoFrameCallback" in this.video) this.video.requestVideoFrameCallback(this.mbTick);
    this.video.onloadeddata = () => this.onPos();
    this.timers.push(window.setInterval(() => this.syncAudio(false), 150));

    // timeline
    this.canvas.onmousedown = (e) => this.tlDown(e);
    this.canvas.onmousemove = (e) => this.tlHover(e);
    this.canvas.addEventListener("wheel", (e) => this.tlWheel(e), { passive: false });
    new ResizeObserver(() => this.draw()).observe(this.canvas);
    this.changed();
    this.volumesChanged();
    this.fxChanged();
  }

  // ---------------------------------------------------------------- effets
  /** Les effets sous forme de blocs, un par ligne au-dessus des images. */
  blocks(): Blk[] {
    const f = this.fx, out: Blk[] = [];
    if (f.slow) out.push({ kind: "slow", i: 0, a: f.slow.a, b: f.slow.b, label: `${tr("Ralenti") ?? "Ralenti"} ${fmtX2(f.slow.k)}`, color: "#ff9f1a" });
    if (f.zoom) out.push({ kind: "zoom", i: 0, a: f.zoom.a, b: f.zoom.b, label: `${tr("Zoom") ?? "Zoom"} ${fmtX(Math.round(f.zoom.z * 10) / 10)}`, color: "#b46bff" });
    if (f.motion) out.push({ kind: "motion", i: 0, a: f.motion.a, b: f.motion.b, label: `${tr("Mouvement") ?? "Mouvement"} ${pctOf(f.motion.strength)}`, color: "#1fc7a2" });
    f.blur.forEach((b, i) => out.push({ kind: "blur", i, a: b[4], b: b[5], label: `${tr("Flou") ?? "Flou"} ${i + 1} · ${pctOf(b[6] ?? 1)}`, color: "#3d9bff" }));
    return out;
  }

  isSel(k: string, i = 0) { const s = this.sel; return !!s && s.kind === k && (s.kind !== "blur" || s.i === i); }

  /** Un nouvel effet arrive à la tête de lecture, choisi, prêt à être ajusté. */
  addFx(kind: "blur" | One) {
    const len = kind === "blur" ? 3 : 2;
    let a = Math.max(this.tin, Math.min(this.video.currentTime, this.tout - 0.5));
    const b = Math.min(this.dur, a + len);
    a = Math.max(0, Math.min(a, b - 0.3));
    if (kind === "slow") { if (!this.fx.slow) this.fx.slow = { a, b, k: 0.5 }; this.sel = { kind }; }
    else if (kind === "zoom") { if (!this.fx.zoom) this.fx.zoom = { a, b, z: 2, cx: 0.5, cy: 0.5 }; this.sel = { kind }; }
    else if (kind === "motion") { if (!this.fx.motion) this.fx.motion = { a: this.tin, b: this.tout, strength: 0.5 }; this.sel = { kind }; }
    else { this.fx.blur.push([0.35, 0.35, 0.3, 0.25, a, b, 1]); this.sel = { kind, i: this.fx.blur.length - 1 }; }
    this.video.pause();
    this.commit(); this.fxChanged();
  }

  deleteSel() {
    const s = this.sel;
    if (!s) return false;
    if (s.kind === "blur") this.fx.blur.splice(s.i, 1);
    else this.fx[s.kind] = null;
    this.sel = null;
    this.commit(); this.fxChanged();
    return true;
  }

  fxChanged() {
    const box = this.root.querySelector("#fx-props") as HTMLElement | null;
    if (!box) return;
    const f = this.fx, s = this.sel;
    if (s?.kind === "blur" && !f.blur[s.i]) this.sel = null;
    if (s && s.kind !== "blur" && !f[s.kind]) this.sel = null;
    this.root.querySelectorAll<HTMLElement>(".fx-tile").forEach((t) => t.classList.toggle("on", !!this.sel && this.sel.kind === t.dataset.add));
    // réglage précis : un curseur et sa valeur ; l'aperçu suit pendant qu'on le tire
    const slider = (min: number, max: number, step: number, val: number, show: (v: number) => string, ends: [string, string]) =>
      `<div class="fxslide"><input type="range" min="${min}" max="${max}" step="${step}" value="${val}"><b class="fxval">${show(val)}</b></div>
       <div class="fxends small"><span>${ends[0]}</span><span>${ends[1]}</span></div>`;
    const wire = (show: (v: number) => string, set: (v: number) => void) => {
      const r = box.querySelector<HTMLInputElement>(".fxslide input"), out = box.querySelector<HTMLElement>(".fxval");
      if (!r || !out) return;
      r.oninput = () => { const v = Number(r.value); set(v); out.textContent = show(v); this.livePreview(); };
      r.onchange = () => { this.commit(); this.fxChanged(); };
    };
    const del = `<button class="btn" id="fx-del" style="margin:0">${icon("trash", 16)}<span>Enlever</span></button>`;
    const range = (a: number, b: number) => `<span class="small">${fmtTime(a)} → ${fmtTime(b)}</span>`;
    const cur = this.sel;
    if (!cur) {
      box.innerHTML = `<div class="small">${this.blocks().length
        ? "<span>Clique sur un effet de la frise pour le régler. Glisse-le pour le déplacer, tire ses bords pour changer sa durée.</span>"
        : "<span>Ajoute un effet : il apparaît sur la frise, à la tête de lecture. Glisse-le pour le déplacer, tire ses bords pour changer sa durée.</span>"}</div>`;
    } else if (cur.kind === "slow") {
      const v = f.slow!;
      const show = (k: number) => `${fmtX2(k)} · ${Math.round(k * 100)} %`;
      box.innerHTML = `<div class="fx-head"><b>${icon("slow", 16)}<span>Ralenti</span></b>${range(v.a, v.b)}</div>
        <div class="small">Vitesse du passage</div>
        ${slider(0.1, 0.95, 0.05, v.k, show, ["Très lent", "Presque normal"])}
        <div class="small">Le son de ce passage est ralenti aussi.</div><div class="fxrow">${del}</div>`;
      wire(show, (k) => (v.k = k));
    } else if (cur.kind === "zoom") {
      const v = f.zoom!;
      const show = (z: number) => fmtX(Math.round(z * 10) / 10);
      box.innerHTML = `<div class="fx-head"><b>${icon("zoom", 16)}<span>Zoom</span></b>${range(v.a, v.b)}</div>
        <div class="small">Force du zoom</div>
        ${slider(1.1, 4, 0.1, v.z, show, ["Léger", "Très proche"])}
        <div class="small">Clique sur la vidéo pour choisir le centre du zoom.</div><div class="fxrow">${del}</div>`;
      wire(show, (z) => (v.z = z));
    } else if (cur.kind === "motion") {
      const v = f.motion!;
      box.innerHTML = `<div class="fx-head"><b>${icon("motion", 16)}<span>Flou de mouvement</span></b>${range(v.a, v.b)}</div>
        <div class="small">Force du flou</div>
        ${slider(0, 1, 0.01, v.strength, pctOf, ["0 %", "100 %"])}
        <div class="small"><span>Lisse les mouvements rapides et les saccades, comme une vraie caméra.</span>
        <span>Avec l'amélioration IA, il est ajouté après l'agrandissement.</span></div><div class="fxrow">${del}</div>`;
      wire(pctOf, (s) => { v.strength = s; this.mbFresh = true; });
    } else if (cur.kind === "blur") {
      const v = f.blur[cur.i];
      box.innerHTML = `<div class="fx-head"><b>${icon("blur", 16)}<span>Flou</span> ${cur.i + 1}</b>${range(v[4], v[5])}</div>
        <div class="small">Force du flou</div>
        ${slider(0, 1, 0.01, v[6] ?? 1, pctOf, ["Léger", "Illisible"])}
        <div class="small">Déplace la zone sur la vidéo, tire son coin pour changer sa taille.</div><div class="fxrow">${del}</div>`;
      wire(pctOf, (s) => (v[6] = s));
    }
    box.querySelector<HTMLElement>("#fx-del")?.addEventListener("click", () => this.deleteSel());
    this.layoutTl();
    this.renderOverlay();
    this.applyPreview();
    this.draw();
    this.updatePlan();
  }

  /** Hauteur de la frise : une ligne par effet au-dessus des images. */
  fxH() { return Math.max(1, this.blocks().length) * FX_ROW + 4; }
  fy() { return RULER_H + this.fxH(); }

  layoutTl() {
    const h = this.root.querySelector("#ed-fxhead") as HTMLElement | null;
    if (h) h.style.height = `${this.fxH()}px`;
    if (this.canvas) this.canvas.style.height = `${this.fy() + FRAMES_H + 6 + LANE_H * Math.max(1, this.names.length) + 4}px`;
  }

  /** Le calque des effets suit exactement l'image (bandes noires exclues). */
  layoutOverlay() {
    const v = this.video, ov = this.root.querySelector("#ed-ov") as HTMLElement | null;
    if (!v || !ov) return;
    const W = v.clientWidth, H = v.clientHeight, vw = v.videoWidth || 16, vh = v.videoHeight || 9;
    const sc = Math.min(W / vw, H / vh), w = vw * sc, h = vh * sc;
    Object.assign(ov.style, { left: `${(W - w) / 2}px`, top: `${(H - h) / 2}px`, width: `${w}px`, height: `${h}px` });
    this.applyPreview();
  }

  renderOverlay() {
    const ov = this.root.querySelector("#ed-ov") as HTMLElement | null;
    if (!ov) return;
    ov.replaceChildren();
    const pct = (b: number[]) => ({ left: `${b[0] * 100}%`, top: `${b[1] * 100}%`, width: `${b[2] * 100}%`, height: `${b[3] * 100}%` });
    this.fx.blur.forEach((b, i) => {
      const d = document.createElement("div");
      d.className = "fx-box" + (this.isSel("blur", i) ? " sel" : "");
      d.dataset.i = String(i);
      Object.assign(d.style, pct(b));
      d.innerHTML = `<span class="fx-n">${i + 1}</span><button class="fx-x" title="Enlever cette zone floue">${icon("close", 14)}</button><span class="fx-rs"></span>`;
      d.querySelector<HTMLElement>(".fx-x")!.onclick = (e) => { e.stopPropagation(); this.sel = { kind: "blur", i }; this.deleteSel(); };
      d.onmousedown = (e) => {
        if ((e.target as HTMLElement).closest(".fx-x")) return;
        e.preventDefault(); e.stopPropagation();
        this.video.pause();
        const resize = (e.target as HTMLElement).classList.contains("fx-rs");
        const r = ov.getBoundingClientRect(), x0 = e.clientX, y0 = e.clientY, s0 = [...b];
        if (!this.isSel("blur", i)) { this.sel = { kind: "blur", i }; this.fxChanged(); }
        const el = ov.querySelector<HTMLElement>(`.fx-box[data-i="${i}"]`)!;
        const mv = (ev: MouseEvent) => {
          const dx = (ev.clientX - x0) / r.width, dy = (ev.clientY - y0) / r.height;
          if (resize) { b[2] = Math.max(0.03, Math.min(1 - b[0], s0[2] + dx)); b[3] = Math.max(0.03, Math.min(1 - b[1], s0[3] + dy)); }
          else { b[0] = Math.max(0, Math.min(1 - b[2], s0[0] + dx)); b[1] = Math.max(0, Math.min(1 - b[3], s0[1] + dy)); }
          Object.assign(el.style, pct(b));
        };
        const up = () => { removeEventListener("mousemove", mv); removeEventListener("mouseup", up); this.commit(); };
        addEventListener("mousemove", mv); addEventListener("mouseup", up);
      };
      ov.append(d);
    });
    const z = this.fx.zoom;
    if (z && this.isSel("zoom")) {
      const w = 1 / z.z, x = Math.max(0, Math.min(1 - w, z.cx - w / 2)), y = Math.max(0, Math.min(1 - w, z.cy - w / 2));
      const a = document.createElement("div");
      a.className = "fx-zoomarea";
      Object.assign(a.style, pct([x, y, w, w]));
      ov.append(a);
    }
    this.blurVisibility();
  }

  /** Pendant qu'on tire un curseur : l'aperçu et la frise suivent, sans tout reconstruire. */
  livePreview() {
    this.blurVisibility();
    this.applyPreview();
    this.mbDraw(true);
    this.draw();
  }

  /** Aperçu en direct : zoom (départ et fin en douceur) et ralenti pendant leur bloc. */
  applyPreview() {
    const st = this.root.querySelector("#ed-stage") as HTMLElement | null, ov = this.root.querySelector("#ed-ov") as HTMLElement | null;
    if (!st || !ov || !this.video) return;
    const t = this.video.currentTime, zf = this.fx.zoom, sl = this.fx.slow;
    let z = 1;
    if (zf && t >= zf.a && t <= zf.b) {
      const r = Math.max(0, Math.min(1, Math.min(t - zf.a, zf.b - t) / 0.35)), e = r * r * (3 - 2 * r);
      z = 1 + (zf.z - 1) * e;
    }
    if (z > 1.005 && zf) {
      const w = 1 / z, x = Math.max(0, Math.min(1 - w, zf.cx - w / 2)), y = Math.max(0, Math.min(1 - w, zf.cy - w / 2));
      const L = ov.offsetLeft, T = ov.offsetTop, Wc = ov.offsetWidth, Hc = ov.offsetHeight, k = 1 - 1 / z;
      st.style.transformOrigin = `${(L + x * Wc) / k}px ${(T + y * Hc) / k}px`;
      st.style.transform = `scale(${z})`;
    } else st.style.transform = "";
    st.classList.toggle("zoomed", z > 1.005);
    const rate = sl && t >= sl.a && t <= sl.b ? sl.k : 1;
    if (this.video.playbackRate !== rate) this.video.playbackRate = rate;
    this.mbDraw();
  }

  // Aperçu du flou de mouvement : chaque nouvelle image se mêle aux précédentes sur un calque.
  mbFresh = true;
  mbTick = () => {
    if (this.closed || !this.video) return;
    this.mbDraw(true);
    this.video.requestVideoFrameCallback(this.mbTick);
  };
  mbDraw(frame = false) {
    const cv = this.root.querySelector<HTMLCanvasElement>("#ed-mb"), v = this.video, m = this.fx.motion;
    if (!cv || !v) return;
    const on = !!m && v.currentTime >= m.a && v.currentTime < m.b && v.videoWidth > 0;
    if (!on) { if (cv.style.display !== "none") cv.style.display = "none"; this.mbFresh = true; return; }
    if (!frame && !this.mbFresh) return;
    if (cv.width !== v.videoWidth || cv.height !== v.videoHeight) { cv.width = v.videoWidth; cv.height = v.videoHeight; this.mbFresh = true; }
    const n = Math.max(2, Math.min(8, Math.round(0.1 * (this.info?.fps || 60))));
    const g = cv.getContext("2d")!;
    g.globalAlpha = this.mbFresh ? 1 : Math.max(1 / n, 1 - m!.strength);
    g.drawImage(v, 0, 0, cv.width, cv.height);
    g.globalAlpha = 1;
    this.mbFresh = false;
    cv.style.display = "block";
  }

  /** Une zone floue n'est floutée sur l'aperçu que pendant son bloc (la zone choisie reste visible). */
  blurVisibility() {
    const t = this.video?.currentTime ?? 0;
    this.root.querySelectorAll<HTMLElement>("#ed-ov .fx-box[data-i]").forEach((d) => {
      const b = this.fx.blur[Number(d.dataset.i)];
      d.classList.toggle("off", !b || t < b[4] || t >= b[5]);
      if (b) d.style.setProperty("--bl", `${(14 * (b[6] ?? 1)).toFixed(1)}px`);
    });
  }

  setSource(at = 0) {
    this.video.src = convertFileSrc(this.path) + `?v=${Date.now()}`;
    this.video.currentTime = at;
  }

  releaseFile() {
    this.video.pause();
    this.video.removeAttribute("src");
    this.video.load();
  }

  /** Recette → état de l'éditeur (début, fin, volumes, effets). */
  applyRecipe(r: Recipe) {
    this.tin = Math.max(0, Math.min(r.t_in, this.dur));
    this.tout = Math.max(this.tin, Math.min(r.t_out, this.dur));
    this.tracks = this.names.map((_, i) => {
      const v = r.volumes?.[i] ?? 1;
      return v <= 0.001 ? { vol: 100, muted: true } : { vol: Math.round(v * 100), muted: false };
    });
    const e = r.effects ?? {};
    this.fx = {
      blur: (e.blur ?? []).map((b: number[]) => [b[0], b[1], b[2], b[3], b[4] ?? 0, b[5] ?? 1e9, b[6] ?? 1] as Box),
      slow: e.passage ? { a: e.passage.a, b: e.passage.b, k: e.passage.speed ?? 0.5 } : null,
      zoom: e.zoom ? { a: e.zoom.a, b: e.zoom.b, z: e.zoom.zoom ?? 2, cx: e.zoom.cx ?? 0.5, cy: e.zoom.cy ?? 0.5 } : null,
      motion: e.motion ? { a: e.motion.a, b: e.motion.b, strength: e.motion.strength ?? 0.5 } : null,
    } as Fx;
  }

  recipeData(): Recipe {
    return { t_in: this.tin, t_out: this.tout, volumes: this.names.map((_, i) => this.vol(i)), effects: this.settings("hq").effects };
  }

  hasFx() { return this.fx.blur.length > 0 || !!this.fx.slow || !!this.fx.zoom || !!this.fx.motion; }

  header() {
    const i = this.info;
    const $ = (s: string) => this.root.querySelector(s) as HTMLElement;
    $("#ed-title").textContent = (this.recipePath ?? this.path).split("\\").pop()!.replace(/\.(mp4|flashrec)$/i, "");
    const save = this.root.querySelector("#ed-save span");
    if (save) save.textContent = this.recipePath ? "Enregistrer le montage" : "Sauvegarder";
    if (this.recipePath) {
      $("#ed-sub").innerHTML = `<span class="ed-recipe">${icon("layers", 13)} <span>Montage sans copie</span></span>  ·  <span>lit</span> « ${esc(this.path.split("\\").pop()!.replace(/\.mp4$/i, ""))} »  ·  ${Math.round(this.tout - this.tin)} s`;
      return;
    }
    const d = new Date(i.mtime * 1000);
    const when = `${d.toLocaleDateString("fr-FR")} ${d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" })}`;
    $("#ed-sub").textContent = `${when}  ·  ${Math.round(i.duration)} s  ·  ${i.width}×${i.height} ${Math.round(i.fps)} i/s  ·  ${Math.round(i.size / 1e6)} Mo  ·  ${i.tracks.length ? i.tracks.join(", ") : "pas de son"}`;
  }

  // ---------------------------------------------------------------- son
  async loadAudio(files: string[]) {
    if (!files.length) return;
    try {
      this.audio = new AudioContext({ sampleRate: 48000 });
      this.buffers = await Promise.all(files.map(async (f) => {
        const r = await fetch(convertFileSrc(f));
        return this.audio!.decodeAudioData(await r.arrayBuffer());
      }));
      if (this.closed) return;
      this.gains = this.buffers.map(() => { const g = this.audio!.createGain(); g.connect(this.audio!.destination); return g; });
      this.peaks = this.buffers.map((b) => {
        const n = 1600, out = new Float32Array(n), ch = [b.getChannelData(0), b.getChannelData(b.numberOfChannels > 1 ? 1 : 0)];
        const step = b.length / n;
        for (let i = 0; i < n; i++) {
          let m = 0;
          const s0 = Math.floor(i * step), s1 = Math.min(b.length, Math.floor((i + 1) * step));
          for (let s = s0; s < s1; s += 4) m = Math.max(m, Math.abs(ch[0][s]), Math.abs(ch[1][s]));
          out[i] = m;
        }
        return out;
      });
      (this.root.querySelector("#ed-aload") as HTMLElement).style.display = "none";
      this.volumesChanged();
      if (!this.video.paused) this.syncAudio(true);
    } catch (e) {
      (this.root.querySelector("#ed-aload") as HTMLElement).textContent = `Audio illisible : ${e}`;
    }
  }

  vol(i: number) { const t = this.tracks[i]; return t.muted ? 0 : t.vol / 100; }

  stopAudio() {
    for (const s of this.sources) { try { s.stop(); } catch { /* déjà arrêtée */ } }
    this.sources = [];
  }

  syncAudio(force: boolean) {
    if (!this.audio || !this.buffers.length) return;
    if (this.video.paused || this.video.playbackRate !== 1) { if (this.sources.length) this.stopAudio(); return; }
    const pos = this.video.currentTime;
    const expected = this.audioStart + (this.audio.currentTime - this.audioT0);
    if (!force && this.sources.length && Math.abs(expected - pos) < 0.09) return;
    this.stopAudio();
    if (this.audio.state === "suspended") this.audio.resume();
    this.audioStart = pos;
    this.audioT0 = this.audio.currentTime + 0.02;
    this.sources = this.buffers.map((b, i) => {
      const s = this.audio!.createBufferSource();
      s.buffer = b;
      s.connect(this.gains[i]);
      if (pos < b.duration) s.start(this.audioT0, pos);
      return s;
    });
  }

  volumesChanged() {
    this.gains.forEach((g, i) => (g.gain.value = this.vol(i)));
    this.root.querySelectorAll<HTMLElement>(".thead").forEach((h, i) => {
      h.classList.toggle("muted", this.tracks[i].muted);
      h.querySelector(".mute")!.innerHTML = icon(this.tracks[i].muted ? "mute" : "volume", 16);
      (h.querySelector(".mute") as HTMLElement).title = this.tracks[i].muted ? "Remettre cette piste" : "Couper cette piste";
      const r = h.querySelector("input")!;
      r.value = String(this.tracks[i].vol);
      h.querySelector(".pct")!.textContent = `${this.tracks[i].vol} %`;
    });
    const kept = this.names.filter((_, i) => this.vol(i) > 0.001), cut = this.names.filter((_, i) => this.vol(i) <= 0.001);
    let t = "Son exporté : " + (kept.length ? kept.join(", ") : "aucun (clip muet)");
    if (cut.length) t += "  ·  coupé : " + cut.join(", ");
    (this.root.querySelector("#ed-mix") as HTMLElement).textContent = this.names.length ? t : "";
    this.draw();
    this.updateSave();
    this.updatePlan();
  }

  // ---------------------------------------------------------------- lecture
  togglePlay() {
    if (!this.video.paused) { this.video.pause(); return; }
    const p = this.video.currentTime;
    if (p < this.tin || p >= this.tout - 0.05) this.video.currentTime = this.tin;
    this.video.play();
  }

  seek(t: number) {
    this.video.currentTime = Math.max(0, Math.min(this.dur, t));
    this.onPos();
  }

  tick() {
    if (this.closed || this.video.paused) return;
    this.onPos();
    requestAnimationFrame(() => this.tick());
  }

  onPos() {
    const t = this.video.currentTime;
    if (!this.video.paused && t >= this.tout) {
      const loop = this.root.querySelector("#ed-loop")?.classList.contains("on");
      if (loop) this.video.currentTime = this.tin;
      else { this.video.pause(); this.video.currentTime = this.tout; }
    }
    const el = this.root.querySelector("#ed-time");
    if (el) el.textContent = `${fmtTime(this.video.currentTime)} / ${fmtTime(this.dur)}`;
    this.applyPreview();
    if (this.fullscreen) {
      const q = (s: string) => this.root.querySelector(s) as HTMLElement;
      q("#fs-time").textContent = `${fmtTime(this.video.currentTime)} / ${fmtTime(this.dur)}`;
      q("#fs-head").style.left = `${(this.video.currentTime / this.dur) * 100}%`;
      q("#fs-sel").style.left = `${(this.tin / this.dur) * 100}%`;
      q("#fs-sel").style.width = `${((this.tout - this.tin) / this.dur) * 100}%`;
    }
    this.draw();
  }

  // ---------------------------------------------------------------- plein écran
  fullscreen = false;
  barTimer = 0;

  async toggleFullscreen() {
    this.fullscreen = !this.fullscreen;
    document.body.classList.toggle("ed-full", this.fullscreen);
    await getCurrentWindow().setFullscreen(this.fullscreen).catch(() => {});
    this.wakeBar();
    this.onPos();
  }

  /** Les commandes du plein écran se cachent après 2,5 s sans bouger la souris (pendant la lecture). */
  wakeBar() {
    const box = this.root.querySelector("#ed-vbox");
    if (!box) return;
    box.classList.remove("idle");
    clearTimeout(this.barTimer);
    this.barTimer = window.setTimeout(() => {
      if (this.fullscreen && !this.video.paused) box.classList.add("idle");
    }, 2500);
  }

  // ---------------------------------------------------------------- frise
  /** pixels par seconde avec le zoom de la frise */
  pps() { return (this.canvas.clientWidth * this.tz) / Math.max(0.1, this.dur); }
  clampView() { this.t0 = Math.max(0, Math.min(this.t0, this.dur - this.dur / this.tz)); }
  x2t(x: number) { return Math.max(0, Math.min(this.dur, this.t0 + x / this.pps())); }
  t2x(t: number) { return (t - this.t0) * this.pps(); }

  zoomTl(f: number, atX = this.t2x(this.video?.currentTime ?? 0)) {
    const t = this.x2t(atX);
    this.tz = Math.max(1, Math.min(40, this.tz * f));
    this.t0 = t - atX / this.pps();
    this.clampView();
    this.draw();
  }

  tlWheel(e: WheelEvent) {
    e.preventDefault();
    const x = e.clientX - this.canvas.getBoundingClientRect().left;
    if (e.ctrlKey) return this.zoomTl(e.deltaY < 0 ? 1.25 : 0.8, x);
    if (this.tz <= 1) return;
    this.t0 += ((e.deltaX || e.deltaY) / this.pps()) * 0.8;
    this.clampView();
    this.draw();
  }

  /** Ce qui est sous la souris : poignée de découpe, bord ou corps d'un bloc d'effet. */
  hitAt(x: number, y: number): null | { kind: string; i: number; edge: "a" | "b" | "move" } {
    if (y >= RULER_H && y < this.fy()) {
      const row = Math.floor((y - RULER_H - 2) / FX_ROW), bl = this.blocks()[row];
      if (!bl) return null;
      const xa = this.t2x(bl.a), xb = this.t2x(bl.b);
      if (x < xa - 6 || x > xb + 6) return null;
      const edge = Math.abs(x - xa) < 8 ? "a" : Math.abs(x - xb) < 8 ? "b" : "move";
      return { kind: bl.kind, i: bl.i, edge };
    }
    if (y >= this.fy()) {
      if (Math.abs(x - this.t2x(this.tin)) < 10) return { kind: "in", i: 0, edge: "a" };
      if (Math.abs(x - this.t2x(this.tout)) < 10) return { kind: "out", i: 0, edge: "b" };
    }
    return null;
  }

  tlHover(e: MouseEvent) {
    if (this.drag || this.tlDrag) return;
    const r = this.canvas.getBoundingClientRect(), h = this.hitAt(e.clientX - r.left, e.clientY - r.top);
    this.canvas.style.cursor = !h ? "pointer" : h.edge === "move" ? "grab" : "ew-resize";
  }

  /** Lit et écrit le début / la fin d'un bloc. */
  span(kind: string, i: number): [number, number] {
    const f = this.fx;
    if (kind === "slow") return [f.slow!.a, f.slow!.b];
    if (kind === "zoom") return [f.zoom!.a, f.zoom!.b];
    if (kind === "motion") return [f.motion!.a, f.motion!.b];
    return [f.blur[i][4], f.blur[i][5]];
  }
  setSpan(kind: string, i: number, a: number, b: number) {
    const f = this.fx;
    if (kind === "slow") { f.slow!.a = a; f.slow!.b = b; }
    else if (kind === "zoom") { f.zoom!.a = a; f.zoom!.b = b; }
    else if (kind === "motion") { f.motion!.a = a; f.motion!.b = b; }
    else { f.blur[i][4] = a; f.blur[i][5] = b; }
  }

  tlDown(e: MouseEvent) {
    const r = this.canvas.getBoundingClientRect(), x = e.clientX - r.left, y = e.clientY - r.top;
    const h = this.hitAt(x, y);
    const wasPlaying = !this.video.paused;
    if (h && h.kind !== "in" && h.kind !== "out") {
      // bloc d'effet : le choisir, puis le déplacer ou l'étirer
      this.video.pause();
      this.sel = h.kind === "blur" ? { kind: "blur", i: h.i } : { kind: h.kind as One };
      const [a, b] = this.span(h.kind, h.i);
      this.tlDrag = { ...h, off: this.x2t(x) - a, len: b - a };
      this.fxChanged();
      this.canvas.style.cursor = h.edge === "move" ? "grabbing" : "ew-resize";
      const move = (ev: MouseEvent) => {
        const d = this.tlDrag!, t = this.x2t(ev.clientX - r.left), [a0, b0] = this.span(d.kind, d.i);
        if (d.edge === "move") { const na = Math.max(0, Math.min(this.dur - d.len, t - d.off)); this.setSpan(d.kind, d.i, na, na + d.len); this.seek(na); }
        else if (d.edge === "a") { const na = Math.max(0, Math.min(t, b0 - 0.3)); this.setSpan(d.kind, d.i, na, b0); this.seek(na); }
        else { const nb = Math.min(this.dur, Math.max(t, a0 + 0.3)); this.setSpan(d.kind, d.i, a0, nb); this.seek(nb); }
        this.draw();
      };
      const up = () => {
        removeEventListener("mousemove", move); removeEventListener("mouseup", up);
        this.tlDrag = null; this.commit(); this.fxChanged();
      };
      addEventListener("mousemove", move); addEventListener("mouseup", up);
      return;
    }
    if (!h && y >= RULER_H && y < this.fy() && this.sel) { this.sel = null; this.fxChanged(); }
    this.drag = h?.kind === "in" ? "in" : h?.kind === "out" ? "out" : "head";
    if (this.drag !== "head") this.video.pause();
    const move = (ev: MouseEvent) => {
      const t = this.x2t(ev.clientX - r.left);
      if (this.drag === "in") { this.tin = Math.min(t, this.tout - 0.3); this.seek(this.tin); this.changed(); }
      else if (this.drag === "out") { this.tout = Math.max(t, this.tin + 0.3); this.seek(this.tout); this.changed(); }
      else this.seek(t);
    };
    const up = () => {
      removeEventListener("mousemove", move);
      removeEventListener("mouseup", up);
      if (this.drag !== "head") this.commit();
      else if (wasPlaying && this.video.paused) this.video.play();
      this.drag = null;
    };
    addEventListener("mousemove", move);
    addEventListener("mouseup", up);
    move(e);
  }

  draw() {
    this.blurVisibility();
    const c = this.canvas;
    if (!c || this.closed) return;
    const dpr = devicePixelRatio || 1, W = c.clientWidth, H = c.clientHeight;
    if (c.width !== Math.round(W * dpr) || c.height !== Math.round(H * dpr)) { c.width = Math.round(W * dpr); c.height = Math.round(H * dpr); }
    const g = c.getContext("2d")!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, W, H);
    const css = getComputedStyle(document.documentElement);
    const muted = css.getPropertyValue("--muted").trim(), border = css.getPropertyValue("--border").trim();
    // pendant la lecture, la frise zoomée suit la tête de lecture
    if (this.video && !this.video.paused && this.tz > 1) {
      const xp = this.t2x(this.video.currentTime);
      if (xp > W - 30 || xp < 0) { this.t0 = this.video.currentTime - (W * 0.15) / this.pps(); this.clampView(); }
    }
    const pps = this.pps(), FY = this.fy();
    // règle
    g.fillStyle = muted;
    g.font = "10px Segoe UI";
    const steps = [0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120];
    const step = steps.find((s) => pps * s >= 64) ?? 300;
    for (let t = Math.floor(this.t0 / step) * step; t <= this.dur; t += step) {
      const x = this.t2x(t);
      if (x > W) break;
      if (x < -40) continue;
      g.fillRect(x, RULER_H - 7, 1, 6);
      g.fillText(step < 1 ? fmtTime(t) : fmtTime(t).replace(/\.\d$/, ""), x + 3, 11);
    }
    // effets : un bloc par ligne
    const bl = this.blocks();
    g.fillStyle = "rgba(255,255,255,.025)";
    g.fillRect(0, RULER_H, W, this.fxH());
    if (!bl.length) {
      g.fillStyle = muted; g.font = "11px Segoe UI";
      g.fillText(tr("Les effets ajoutés apparaissent ici") ?? "Les effets ajoutés apparaissent ici", 8, RULER_H + 15);
    }
    g.font = "600 11px Segoe UI";
    bl.forEach((b, row) => {
      const xa = this.t2x(b.a), xb = this.t2x(b.b), y = RULER_H + 2 + row * FX_ROW, w = Math.max(4, xb - xa), sel = this.isSel(b.kind, b.i);
      g.globalAlpha = sel ? 1 : 0.78;
      g.fillStyle = b.color;
      g.beginPath(); g.roundRect(xa, y, w, FX_ROW - 3, 5); g.fill();
      g.globalAlpha = 1;
      if (sel) {
        g.strokeStyle = "#fff"; g.lineWidth = 2;
        g.beginPath(); g.roundRect(xa + 1, y + 1, w - 2, FX_ROW - 5, 4); g.stroke();
        g.fillStyle = "#fff";
        g.fillRect(xa + 3, y + 5, 2, FX_ROW - 13); g.fillRect(xb - 5, y + 5, 2, FX_ROW - 13);
      }
      const lx = Math.max(xa, 0);
      g.save(); g.beginPath(); g.rect(lx + 8, y, Math.max(0, xb - lx - 14), FX_ROW); g.clip();
      g.fillStyle = "#fff"; g.fillText(b.label, lx + 9, y + 13);
      g.restore();
    });
    // images
    g.fillStyle = "#000";
    g.fillRect(0, FY, W, FRAMES_H);
    if (this.frames.length) {
      const fw = (this.dur / this.frames.length) * pps;
      this.frames.forEach((im, i) => {
        const x = this.t2x((i * this.dur) / this.frames.length);
        if (x > W || x + fw < 0 || !im.complete || !im.naturalWidth) return;
        // on garde la forme de l'image : rognée au milieu si la case est plus étroite, répétée si elle est plus large
        const cw = Math.min(fw, (FRAMES_H * im.naturalWidth) / im.naturalHeight);
        for (let k = 0; k * cw < fw; k++) {
          const w = Math.min(cw, fw - k * cw), sw = (w / FRAMES_H) * im.naturalHeight;
          g.drawImage(im, (im.naturalWidth - sw) / 2, 0, sw, im.naturalHeight, x + k * cw, FY, w + 0.5, FRAMES_H);
        }
      });
    }
    // pistes
    this.names.forEach((n, i) => {
      const y = FY + FRAMES_H + 6 + i * LANE_H;
      g.fillStyle = "rgba(255,255,255,.03)";
      g.fillRect(0, y + 3, W, LANE_H - 6);
      const p = this.peaks[i];
      if (!p) return;
      const col = trackColor(n, i), v = this.vol(i), mid = y + LANE_H / 2, amp = (LANE_H - 10) / 2;
      g.fillStyle = col;
      g.globalAlpha = v <= 0.001 ? 0.18 : 0.85;
      for (let x = 0; x < W; x++) {
        const k = Math.min(p.length - 1, Math.floor((this.x2t(x) / this.dur) * p.length));
        const h = Math.max(0.5, Math.min(1, p[k] * Math.max(v, 0.15)) * amp);
        g.fillRect(x, mid - h, 1, h * 2);
      }
      g.globalAlpha = 1;
      g.fillStyle = border;
      g.fillRect(0, y + LANE_H - 1, W, 1);
    });
    // passages ralenti / zoom visibles sur les images
    for (const b of bl) {
      if (b.kind === "blur") continue;
      const xa = this.t2x(b.a), xb = this.t2x(b.b);
      g.fillStyle = b.color; g.globalAlpha = 0.14;
      g.fillRect(xa, FY, xb - xa, FRAMES_H);
      g.globalAlpha = 1;
    }
    // découpe : hors du clip assombri, le clip gardé encadré avec deux poignées
    const xi = this.t2x(this.tin), xo = this.t2x(this.tout), cut = this.tin > 0.01 || this.tout < this.dur - 0.01;
    g.fillStyle = "rgba(0,0,0,.62)";
    g.fillRect(0, FY, Math.max(0, xi), H - FY);
    g.fillRect(xo, FY, Math.max(0, W - xo), H - FY);
    g.strokeStyle = "#fff"; g.lineWidth = 2;
    g.beginPath(); g.roundRect(xi + 1, FY + 1, xo - xi - 2, FRAMES_H - 2, 4); g.stroke();
    for (const [x, left] of [[xi, true], [xo, false]] as [number, boolean][]) {
      const hx = left ? x : x - 12;
      g.fillStyle = "#fff";
      g.beginPath(); g.roundRect(hx, FY, 12, FRAMES_H, left ? [5, 0, 0, 5] : [0, 5, 5, 0]); g.fill();
      g.fillStyle = "#222";
      g.fillRect(hx + 4.5, FY + FRAMES_H / 2 - 8, 1.2, 16); g.fillRect(hx + 6.8, FY + FRAMES_H / 2 - 8, 1.2, 16);
    }
    if (cut) {
      g.fillStyle = "#fff"; g.font = "600 10px Segoe UI";
      const lbl = `${(this.tout - this.tin).toFixed(1)} s`, tw = g.measureText(lbl).width;
      if (xo - xi > tw + 40) { g.fillStyle = "rgba(0,0,0,.6)"; g.fillRect(xi + 16, FY + FRAMES_H - 16, tw + 8, 13); g.fillStyle = "#fff"; g.fillText(lbl, xi + 20, FY + FRAMES_H - 6); }
    }
    // tête de lecture
    if (this.video) {
      const xp = this.t2x(this.video.currentTime);
      g.fillStyle = "#fff";
      g.fillRect(xp - 1, 0, 2, H);
      g.beginPath();
      g.moveTo(xp - 6, 0); g.lineTo(xp + 6, 0); g.lineTo(xp, 8); g.closePath(); g.fill();
    }
    // barre de défilement quand la frise est zoomée
    if (this.tz > 1) {
      g.fillStyle = "rgba(255,255,255,.25)";
      g.beginPath(); g.roundRect((this.t0 / this.dur) * W, H - 4, Math.max(20, W / this.tz), 3, 2); g.fill();
    }
  }

  // ---------------------------------------------------------------- découpe / historique
  markIn() { this.tin = Math.min(this.video.currentTime, this.tout - 0.3); this.commit(); this.changed(); }
  markOut() { this.tout = Math.max(this.video.currentTime, this.tin + 0.3); this.commit(); this.changed(); }

  changed() {
    const el = this.root.querySelector("#ed-sel");
    if (el) el.textContent = `Sélection ${fmtTime(this.tin)} → ${fmtTime(this.tout)}  ·  ${(this.tout - this.tin).toFixed(1)} s`;
    this.draw();
    this.updateSave();
    this.updatePlan();
  }

  snapshot(): Snap { return { tin: this.tin, tout: this.tout, tracks: this.tracks.map((t) => ({ ...t })), fx: copyFx(this.fx) }; }
  same(a: Snap, b: Snap) { return JSON.stringify(a) === JSON.stringify(b); }

  commit() {
    const cur = this.snapshot();
    if (this.same(cur, this.last)) return;
    this.undoStack.push(this.last);
    if (this.undoStack.length > 100) this.undoStack.shift();
    this.redoStack = [];
    this.last = cur;
    this.updateUndo();
  }

  apply(s: Snap) {
    this.tin = s.tin; this.tout = s.tout;
    this.tracks = s.tracks.map((t) => ({ ...t }));
    this.fx = copyFx(s.fx);
    this.last = this.snapshot();
    this.fxChanged();
    this.volumesChanged();
    this.changed();
    this.updateUndo();
    if (this.video.currentTime < this.tin || this.video.currentTime > this.tout) this.seek(this.tin);
  }

  undo() { if (this.undoStack.length) { this.redoStack.push(this.last); this.apply(this.undoStack.pop()!); } }
  redo() { if (this.redoStack.length) { this.undoStack.push(this.last); this.apply(this.redoStack.pop()!); } }

  updateUndo() {
    (this.root.querySelector("#ed-undo") as HTMLButtonElement).disabled = !this.undoStack.length;
    (this.root.querySelector("#ed-redo") as HTMLButtonElement).disabled = !this.redoStack.length;
  }

  modified() {
    if (this.recipePath) return JSON.stringify(this.snapshot()) !== this.savedSnap;
    return this.tin > 0.05 || this.tout < this.dur - 0.05 || this.tracks.some((t) => t.vol !== 100 || t.muted) || this.hasFx();
  }

  updateSave() {
    const b = this.root.querySelector<HTMLButtonElement>("#ed-save");
    if (b) b.disabled = !this.modified() || this.busy;
  }

  // ---------------------------------------------------------------- export
  settings(preset: string) {
    const cfg = ctx.cfg();
    return {
      preset, t_in: this.tin, t_out: this.tout, volumes: this.names.map((_, i) => this.vol(i)),
      target_mb: Number(cfg.discord_limit_mb) || 10, height: null as number | null, fps: null as number | null,
      priority: cfg.discord_priority === "smooth" ? "smooth" : "sharp", sharpen: !!cfg.sharpen, codec: preset === "discord" && cfg.discord_av1 ? "av1" : "h264", cq: 18,
      effects: {
        blur: this.fx.blur,
        passage: this.fx.slow ? { a: this.fx.slow.a, b: this.fx.slow.b, speed: this.fx.slow.k, zoom: 1 } : null,
        zoom: this.fx.zoom ? { a: this.fx.zoom.a, b: this.fx.zoom.b, speed: 1, zoom: this.fx.zoom.z, cx: this.fx.zoom.cx, cy: this.fx.zoom.cy } : null,
        motion: this.fx.motion ? { ...this.fx.motion } : null,
      },
    };
  }

  updatePlan() {
    this.aiUpdate();
    const lbl = this.root.querySelector("#ed-dlabel");
    if (!lbl) return;
    const mb = Number(ctx.cfg().discord_limit_mb) || 10;
    lbl.textContent = `Envoyer sur Discord  ·  ${mb} Mo`;
    clearTimeout(this.planTimer);
    this.planTimer = window.setTimeout(async () => {
      const p = await invoke<Plan>("export_plan", { path: this.path, settings: this.settings("discord") }).catch(() => null);
      const est = this.root.querySelector("#ed-est");
      if (!p || !est) return;
      est.textContent = p.text + (p.dur > 90 && mb <= 10 ? "  —  astuce : coupe le clip pour gagner en netteté" : "");
    }, 150);
  }

  setBusy(b: boolean, text = "Préparation…") {
    this.busy = b;
    const $ = (s: string) => this.root.querySelector(s) as HTMLElement;
    $("#ed-prog").style.display = b ? "" : "none";
    this.root.querySelectorAll<HTMLButtonElement>("#ed-discord, .big").forEach((x) => (x.disabled = b));
    if (b) { $("#ed-result").style.display = "none"; this.progress(0, text); }
    this.updateSave();
  }

  /** secondes restantes annoncées par l'amélioration IA (-1 : inconnu) */
  etaSecs = -1;

  progress(pct: number, text: string) {
    const bar = this.root.querySelector("#ed-bar") as HTMLElement | null;
    if (!bar) return;
    bar.style.width = `${pct}%`;
    const eta = this.etaSecs >= 0 && pct < 98 ? `  ·  ${fmtMin(this.etaSecs).replace("≈", "~")}` : "";
    (this.root.querySelector("#ed-ptext") as HTMLElement).textContent = `${text}  ${pct} %${eta}`;
  }

  /** Durée estimée de l'amélioration IA de la sélection, en secondes. */
  aiSecs() {
    if (!this.info) return 0;
    const perFrame = (pcTier === "haut" ? 0.33 : pcTier === "bas" ? 2.2 : 0.9) * (this.info.width * this.info.height) / (1920 * 1080);
    return (this.tout - this.tin) * Math.max(1, this.info.fps) * perFrame + 5;
  }

  aiUpdate() {
    const b = this.root.querySelector<HTMLElement>("#ed-ai");
    if (!b || !this.info) return;
    b.style.display = this.info.height <= 1440 ? "" : "none";
    (this.root.querySelector("#ed-aisub") as HTMLElement).textContent = `${fmtMin(this.aiSecs())} · ${this.info.height}p → 4K`;
  }

  /** Amélioration IA (Real-ESRGAN) de la sélection : nouvelle vidéo à côté de l'original. */
  async aiEnhance() {
    if (this.busy || !this.info || this.tout - this.tin < 0.3) return;
    const c = await dialog("Amélioration IA",
      `<span>L'IA redessine chaque image de la sélection et l'agrandit en 4K : texte, pseudos et détails deviennent plus nets.</span><br><br>
       <span>Durée estimée sur ton PC :</span> <b>${fmtMin(this.aiSecs())}</b><br><br>
       ${this.fx.motion ? "<span>Le flou de mouvement de la frise est ajouté après l'agrandissement.</span><br><br>" : ""}
       <span>Le clip d'origine ne change pas : la version améliorée est ajoutée à côté.</span><br>
       <span>Évite de jouer pendant ce temps : la carte graphique travaille à fond.</span>`,
      [["cancel", "Annuler"], ["go", "Lancer l'amélioration", true]]);
    if (c !== "go") return;
    this.video.pause();
    this.etaSecs = -1;
    this.setBusy(true, "Amélioration IA…");
    const un = await listen<{ secs: number }>("job-eta", (e) => (this.etaSecs = e.payload.secs));
    try {
      const out = await invoke<string>("ai_enhance", { path: this.path, tIn: this.tin, tOut: this.tout, volumes: this.names.map((_, i) => this.vol(i)), motion: this.fx.motion ? { ...this.fx.motion } : null });
      un();
      this.etaSecs = -1;
      ctx.onChanged();
      if (this.closed) { ctx.toast("Amélioration IA terminée : la version améliorée est dans tes clips"); return; }
      this.setBusy(false);
      const v = await dialog("Amélioration terminée",
        "<span>La version améliorée est dans tes clips, à côté de l'original. Glisse la barre sur la vidéo pour comparer avant / après.</span>",
        [["later", "Plus tard"], ["see", "Voir avant / après", true]]);
      if (v === "see") ctx.openClip?.(out);
    } catch (e) {
      un();
      this.etaSecs = -1;
      if (this.closed) return;
      this.setBusy(false);
      if (!String(e).includes("annulé")) dialog("Amélioration impossible", esc(String(e)), [["ok", "OK", true]]);
    }
  }

  async export(preset: string, s = this.settings(preset)) {
    if (this.busy || s.t_out - s.t_in < 0.3) return;
    this.video.pause();
    this.setBusy(true);
    try {
      const [out, size] = await invoke<[string, number]>("export_clip", { path: this.path, settings: s });
      if (this.closed) return;
      this.setBusy(false);
      const $ = (q: string) => this.root.querySelector(q) as HTMLElement;
      $("#ed-result").style.display = "";
      $("#ed-rname").textContent = out.split("\\").pop()!;
      $("#ed-rsub").textContent = `${(size / 1e6).toFixed(1)} Mo · copié dans le presse-papiers · Ctrl+V dans Discord`;
      $("#ed-rcopy").onclick = async () => { await invoke("copy_clip", { path: out }); ctx.toast("Copié"); };
      $("#ed-rshow").onclick = () => revealItemInDir(out);
      $("#ed-rsend").style.display = ctx.cfg().discord_webhook ? "" : "none";
      $("#ed-rsend").onclick = () => sendToChannel(out, ctx.toast);
      // export Discord avec un salon choisi : on l'ouvre directement
      if (preset === "discord" && isChannelLink(ctx.cfg().discord_webhook ?? "")) await openChannelWith(out, ctx.toast);
      else ctx.toast("Prêt : fais Ctrl+V dans Discord");
      ctx.onChanged();
    } catch (e) {
      if (this.closed) return;
      this.setBusy(false);
      if (!String(e).includes("annulé")) dialog("Export impossible", esc(String(e)), [["ok", "OK", true]]);
    }
  }

  async exportCustom() {
    const body = `
      <div class="row"><label>Poids maximum</label><div class="stepper"><input id="cx-mb" type="number" min="0" max="100000" value="0"><span>Mo</span></div></div>
      <div class="presets" style="margin:0 0 8px 164px">${[0, 10, 25, 50, 100, 500].map((v) => `<button class="preset" data-mb="${v}">${v ? v + " Mo" : "Libre"}</button>`).join("")}</div>
      <div class="row"><label>Résolution</label><select id="cx-res"><option value="">Auto / source</option>
        <option value="1440">1440p</option><option value="1080">1080p</option><option value="900">900p</option><option value="720">720p</option>
        <option value="540">540p</option><option value="480">480p</option></select></div>
      <div class="row"><label>Images/s</label><select id="cx-fps"><option value="">Source</option><option value="60">60</option><option value="30">30</option></select></div>
      <div class="row"><label>Qualité (poids libre)</label><input type="range" id="cx-cq" min="10" max="32" value="18" style="flex:1"><span id="cx-cql" class="small" style="width:120px"></span></div>
      <label class="switch" style="margin:8px 0"><input type="checkbox" id="cx-sharp" ${ctx.cfg().sharpen ? "checked" : ""}><span class="track"></span><span>Améliorer la netteté</span></label>
      <div class="small" style="margin-top:6px"><span>Avec un poids maximum, la résolution « Auto » garde l'image la plus lisible possible.</span>
        <span>Pour une vraie 4K, utilise « Amélioration IA (4K) ».</span></div>`;
    const p = dialog("Export personnalisé", body, [["cancel", "Annuler"], ["ok", "Exporter", true]]);
    const m = document.querySelector(".modal")!;
    const q = <T extends HTMLElement>(s: string) => m.querySelector(s) as T;
    const cq = q<HTMLInputElement>("#cx-cq"), cql = q<HTMLElement>("#cx-cql");
    const word = (v: number) => (v <= 13 ? "quasi sans perte" : v <= 17 ? "excellente" : v <= 21 ? "très bonne" : v <= 26 ? "bonne" : "légère");
    cq.oninput = () => (cql.textContent = `${cq.value} · ${word(Number(cq.value))}`);
    cq.dispatchEvent(new Event("input"));
    m.querySelectorAll<HTMLElement>(".preset").forEach((b) => (b.onclick = () => (q<HTMLInputElement>("#cx-mb").value = b.dataset.mb!)));
    const vals = () => ({
      mb: Number(q<HTMLInputElement>("#cx-mb").value) || 0, res: q<HTMLSelectElement>("#cx-res").value, fps: q<HTMLSelectElement>("#cx-fps").value,
      codec: "h264", cq: Number(cq.value), sharp: q<HTMLInputElement>("#cx-sharp").checked,
    });
    let v = vals();
    m.addEventListener("input", () => (v = vals()));
    m.addEventListener("click", () => (v = vals()));
    if ((await p) !== "ok") return;
    const s = this.settings("custom");
    s.target_mb = v.mb;
    s.height = v.res ? Number(v.res) : null;
    s.fps = v.fps ? Number(v.fps) : null;
    s.codec = v.codec;
    s.cq = v.cq;
    s.sharpen = v.sharp;
    this.export("custom", s);
  }

  // ---------------------------------------------------------------- sauvegarde
  async askSave(leaving: boolean): Promise<string> {
    if (this.recipePath) {
      if (!leaving) return "copy";
      return dialog("Tu as modifié ce montage", "Enregistrer les changements du montage ?",
        [["copy", "Enregistrer", true], ["discard", "Ne pas enregistrer"], ["cancel", "Annuler"]]);
    }
    const btns: [string, string, boolean?][] = [["replace", "Remplacer l'original"], ["copy", "Garder les deux", true]];
    if (leaving) btns.push(["discard", "Ne pas sauvegarder"]);
    btns.push(["cancel", "Annuler"]);
    return dialog(leaving ? "Tu as modifié ce clip" : "Comment sauvegarder ce clip modifié ?",
      "<span>Remplacer l'original : la version coupée prend sa place.</span><br><span>Garder les deux : la version coupée apparaît à côté de l'original, sans copier la vidéo (elle ne prend presque pas de place).</span>", btns);
  }

  async saveClicked() {
    if (!this.modified() || this.busy) return;
    const c = await this.askSave(false);
    if (c === "replace" || c === "copy") await this.save(c === "replace");
  }

  /** Garder les deux : un montage « recette » de quelques Ko qui lit l'original. */
  async saveRecipe(): Promise<boolean> {
    try {
      const isNew = !this.recipePath;
      const out = await invoke<string>("save_recipe", { source: this.path, recipe: this.recipeData(), existing: this.recipePath });
      this.recipePath = out;
      this.savedSnap = JSON.stringify(this.snapshot());
      if (!this.closed) { this.updateSave(); this.header(); }
      ctx.onChanged();
      ctx.toast(isNew ? "Montage ajouté à tes clips, sans copier la vidéo" : "Montage enregistré");
      return true;
    } catch (e) {
      dialog("Sauvegarde impossible", esc(String(e)), [["ok", "OK", true]]);
      return false;
    }
  }

  async save(replace: boolean): Promise<boolean> {
    if (!replace || this.recipePath) return this.saveRecipe();
    // les montages qui lisent ce clip deviennent d'abord de vraies vidéos (sinon ils seraient faux)
    const deps = await invoke<string[]>("clip_dependents", { path: this.path }).catch(() => [] as string[]);
    if (deps.length) {
      const c = await dialog("Ce clip sert à des montages",
        `<span>Montages qui utilisent ce clip :</span> <b>${deps.length}</b><br><br><span>Pour remplacer l'original, ils doivent d'abord devenir de vraies vidéos (ils prendront alors de la place).</span>`,
        [["bake", "Les transformer, puis remplacer", true], ["cancel", "Annuler"]]);
      if (c !== "bake") return false;
      this.setBusy(true, "Création des vidéos des montages…");
      try { for (const d of deps) await invoke("bake_recipe", { path: d }); }
      catch (e) { this.setBusy(false); dialog("Impossible", esc(String(e)), [["ok", "OK", true]]); return false; }
      this.setBusy(false);
      ctx.onChanged();
    }
    this.video.pause();
    const pos = this.video.currentTime;
    if (replace) this.releaseFile();
    this.setBusy(true, "Sauvegarde du clip…");
    try {
      const tracks = this.names.map((name, index) => ({ index, name, volume: this.vol(index) }));
      const out = this.hasFx()
        ? await invoke<string>("replace_with_effects", { path: this.path, tIn: this.tin, tOut: this.tout, volumes: tracks.map((t) => t.volume), effects: this.settings("hq").effects })
        : await invoke<string>("save_edit", { path: this.path, tIn: this.tin, tOut: this.tout, tracks, replace });
      this.setBusy(false);
      ctx.toast(replace ? "Clip remplacé par la version modifiée" : "Version modifiée ajoutée à tes clips");
      ctx.onChanged();
      if (!this.closed) { this.path = out; this.reset(); }
      return true;
    } catch (e) {
      this.setBusy(false);
      if (replace && !this.closed) this.setSource(pos);
      if (!String(e).includes("annulé")) dialog("Sauvegarde impossible", esc(String(e)), [["ok", "OK", true]]);
      return false;
    }
  }

  /** Recharge le clip (après sauvegarde) : nouvelle durée, pistes, historique vidé. */
  reset() {
    this.stopAudio();
    this.audio?.close();
    this.audio = null;
    this.buffers = []; this.gains = []; this.peaks = []; this.frames = [];
    this.undoStack = []; this.redoStack = [];
    this.timers.forEach(clearInterval);
    this.timers = [];
    this.root.innerHTML = `<div class="ed-loading">${icon("film", 28)}<span>Ouverture du clip…</span></div>`;
    this.load();
  }

  async confirmLeave(): Promise<boolean> {
    if (this.busy) {
      const c = await dialog("Export en cours", "Arrêter l'export en cours ?", [["stop", "Arrêter"], ["cancel", "Continuer l'export", true]]);
      if (c !== "stop") return false;
      await invoke("cancel_job");
      await new Promise((r) => setTimeout(r, 300));
    }
    if (!this.info || !this.modified()) return true;
    const c = await this.askSave(true);
    if (c === "cancel") return false;
    if (c === "discard") return true;
    return this.save(c === "replace");
  }

  // ---------------------------------------------------------------- fichier
  startRename() {
    const t = this.root.querySelector("#ed-title") as HTMLElement;
    if (t.querySelector("input")) return;
    const old = t.textContent!;
    const inp = document.createElement("input");
    inp.className = "rename";
    inp.value = old;
    t.replaceChildren(inp);
    inp.focus();
    inp.select();
    let done = false;
    const finish = async (ok: boolean) => {
      if (done) return;
      done = true;
      const name = inp.value.trim();
      t.textContent = old;
      if (!ok || !name || name === old) return;
      if (this.busy) { ctx.toast("Attends la fin de l'export pour renommer."); return; }
      if (this.recipePath) {
        try { this.recipePath = await invoke<string>("rename_clip", { path: this.recipePath, name }); ctx.onChanged(); } catch (e) { ctx.toast(String(e)); }
        this.header();
        return;
      }
      const pos = this.video.currentTime;
      this.releaseFile();
      await new Promise((r) => setTimeout(r, 150));
      try {
        this.path = await invoke<string>("rename_clip", { path: this.path, name });
        ctx.onChanged();
      } catch (e) { ctx.toast(String(e)); }
      this.setSource(pos);
      this.header();
    };
    inp.onkeydown = (e) => { e.stopPropagation(); if (e.key === "Enter") finish(true); if (e.key === "Escape") finish(false); };
    inp.onblur = () => finish(true);
  }

  async remove() {
    const rp = this.recipePath;
    const q = rp ? "Mettre ce montage à la corbeille ? L'original reste dans tes clips." : "Mettre ce clip à la corbeille ?";
    if ((await dialog("Supprimer", `<span>${q}</span>`, [["cancel", "Annuler"], ["yes", "Mettre à la corbeille", true]])) !== "yes") return;
    if (this.busy) await invoke("cancel_job");
    if (!rp) this.releaseFile();
    await new Promise((r) => setTimeout(r, 150));
    if (await trashClip(rp ?? this.path)) {
      ctx.onChanged();
      this.destroy();
      ed = null;
      ctx.onClose();
    } else ctx.toast("Impossible de supprimer le clip");
  }

  // ---------------------------------------------------------------- clavier
  onKey(e: KeyboardEvent) {
    if (!document.querySelector("#page-editor.on") || document.querySelector(".modal-bg")) return;
    const tag = (e.target as HTMLElement | null)?.tagName ?? "";
    if ((tag === "INPUT" && (e.target as HTMLInputElement).type !== "range") || tag === "SELECT" || tag === "TEXTAREA") return;
    if (!this.info) { if (e.key === "Escape") { e.preventDefault(); closeEditor().then((ok) => ok && ctx.onClose()); } return; }
    const k = e.key, ctrl = e.ctrlKey, frame = 1 / (this.info.fps || 60);
    const act: Record<string, () => void> = {
      " ": () => this.togglePlay(),
      Delete: () => { this.deleteSel(); },
      Backspace: () => { this.deleteSel(); },
      i: () => this.markIn(), I: () => this.markIn(), o: () => this.markOut(), O: () => this.markOut(),
      ArrowLeft: () => this.seek(this.video.currentTime - (e.shiftKey ? 5 : 1)),
      ArrowRight: () => this.seek(this.video.currentTime + (e.shiftKey ? 5 : 1)),
      ",": () => { this.video.pause(); this.seek(this.video.currentTime - frame); },
      ".": () => { this.video.pause(); this.seek(this.video.currentTime + frame); },
      Home: () => this.seek(this.tin),
      m: () => this.toggleMic(), M: () => this.toggleMic(),
      F2: () => this.startRename(),
      Escape: () => (this.fullscreen ? this.toggleFullscreen() : closeEditor().then((ok) => ok && ctx.onClose())),
      f: () => this.toggleFullscreen(), F: () => this.toggleFullscreen(),
    };
    let fn: (() => void) | undefined;
    if (ctrl) {
      const lk = k.toLowerCase();
      if (lk === "z" && !e.shiftKey) fn = () => this.undo();
      else if (lk === "y" || (lk === "z" && e.shiftKey)) fn = () => this.redo();
      else if (lk === "e") fn = () => this.export("discord");
      else if (lk === "s") fn = () => this.saveClicked();
    } else if (!e.altKey) fn = act[k];
    if (fn) { e.preventDefault(); e.stopPropagation(); fn(); }
  }

  toggleMic() {
    const i = this.names.indexOf("Micro");
    if (i < 0) return;
    this.tracks[i].muted = !this.tracks[i].muted;
    this.volumesChanged();
    this.commit();
  }

  destroy() {
    if (this.fullscreen) this.toggleFullscreen();
    this.closed = true;
    removeEventListener("keydown", this.keyHandler, true);
    this.timers.forEach(clearInterval);
    this.stopAudio();
    this.audio?.close();
    if (this.video) this.releaseFile();
    this.root.innerHTML = "";
    document.body.classList.remove("editing");
  }
}
