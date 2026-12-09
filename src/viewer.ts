// Lecture d'un clip « façon YouTube » : grande vidéo à gauche, autres clips à droite, plein écran.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { icon } from "./icons";
import { fmtDur, relTime, type Clip } from "./library";

interface Ctx {
  toast: (t: string, ms?: number) => void;
  go: (id: string) => Promise<void>;
  openEditor: (path: string) => void;
  onChanged: () => void;
}
let ctx: Ctx;
let list: Clip[] = [];
let cur: Clip | null = null;
let video: HTMLVideoElement;
let full = false;
let barTimer = 0;

// ---- son : toutes les pistes (jeu, Discord, micro…) mélangées, sinon le son du jeu seul
let actx: AudioContext | null = null;
let master: GainNode | null = null;
let buffers: AudioBuffer[] = [];
let sources: AudioBufferSourceNode[] = [];
let mixReady = false;
let loadId = 0;

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
const fmtT = (s: number) => {
  s = Math.max(0, s || 0);
  const m = Math.floor(s / 60), r = s - m * 60;
  return `${m}:${r < 10 ? "0" : ""}${r.toFixed(1)}`;
};
const $ = <T extends HTMLElement = HTMLElement>(s: string) => document.querySelector(s) as T;
const SPEEDS = [0.25, 0.5, 1, 1.5, 2];

export function watchPageHtml() {
  return `
  <div class="page" id="page-watch">
    <div class="wt">
      <div class="wt-main">
        <div class="wt-player" id="wt-player">
          <video id="wt-video" preload="auto" playsinline></video>
          <div class="wt-big" id="wt-big">${icon("play", 34)}</div>
          <div class="wt-ctrl">
            <div class="wt-seek" id="wt-seek"><div class="wt-buf" id="wt-buf"></div><div class="wt-fill" id="wt-fill"></div><div class="wt-knob" id="wt-knob"></div><div class="wt-hover" id="wt-hover"></div></div>
            <div class="wt-row">
              <button class="wt-b" id="wt-play" title="Lecture / pause (Espace)">${icon("play", 20)}</button>
              <button class="wt-b" id="wt-back" title="Reculer de 5 s (←)">${icon("undo", 18)}</button>
              <button class="wt-b" id="wt-fwd" title="Avancer de 5 s (→)">${icon("redo", 18)}</button>
              <div class="wt-vol"><button class="wt-b" id="wt-mute" title="Couper le son (M)">${icon("volume", 19)}</button>
                <input type="range" id="wt-volr" min="0" max="1" step="0.02" value="1"></div>
              <span class="wt-time" id="wt-time">0:00.0 / 0:00.0</span>
              <span class="grow"></span>
              <span class="wt-audio" id="wt-audio"></span>
              <button class="wt-b wt-speed" id="wt-speed" title="Vitesse (ralenti pour bien voir)">1×</button>
              <button class="wt-b" id="wt-fs" title="Plein écran (F)">${icon("expand", 18)}</button>
            </div>
          </div>
        </div>
        <h2 class="wt-title" id="wt-title"></h2>
        <div class="wt-bar">
          <div class="wt-meta" id="wt-meta"></div>
          <span class="grow"></span>
          <button class="btn primary" id="wt-edit" style="margin:0">${icon("edit", 16)}<span>Couper / envoyer</span></button>
          <button class="btn" id="wt-copy" style="margin:0" title="Copier le fichier (Ctrl+V dans Discord)">${icon("copy", 16)}<span>Copier</span></button>
          <button class="iconbtn" id="wt-dir" title="Afficher dans l'explorateur">${icon("folder", 18)}</button>
          <button class="iconbtn" id="wt-del" title="Mettre à la corbeille">${icon("trash", 18)}</button>
        </div>
        <div class="wt-tracks" id="wt-tracks"></div>
      </div>
      <aside class="wt-side">
        <div class="wt-side-h">À suivre</div>
        <div id="wt-list"></div>
      </aside>
    </div>
  </div>`;
}

/** Ouvre le lecteur. `from` = la vignette cliquée (pour l'effet d'ouverture). */
export async function openViewer(c: Clip, all: Clip[], from?: HTMLElement) {
  list = all;
  const rect = from?.getBoundingClientRect();
  const thumb = c.thumb ? convertFileSrc(c.thumb) : "";
  const page = $("#page-watch");
  if (rect) page.classList.add("wt-opening");   // rien ne clignote pendant le changement de page
  await ctx.go("watch");
  if (rect) page.classList.remove("page-in");   // la page ne bouge pas : la cible de l'effet reste fixe
  load(c, rect ? OPEN_MS : 0);
  if (rect) zoomFrom(rect, thumb);
}

const OPEN_MS = 480;

/** Effet : la vignette grossit jusqu'à la place du lecteur, puis le reste de la page arrive. */
function zoomFrom(r: DOMRect, thumb: string) {
  // la vignette est posée à sa taille finale puis rétrécie par transform : la carte graphique fait tout,
  // aucun recalcul de mise en page pendant l'effet → fluide
  const page = $("#page-watch");
  const t = $("#wt-player").getBoundingClientRect();
  const ghost = document.createElement("div");
  ghost.className = "wt-ghost";
  ghost.style.backgroundImage = thumb ? `url("${thumb}")` : "";
  Object.assign(ghost.style, { left: `${t.left}px`, top: `${t.top}px`, width: `${t.width}px`, height: `${t.height}px` });
  document.body.append(ghost);
  const sx = r.width / t.width, sy = r.height / t.height;
  ghost.animate(
    [
      { transform: `translate(${r.left - t.left}px, ${r.top - t.top}px) scale(${sx}, ${sy})`, boxShadow: "0 0 0 rgba(0,0,0,0)" },
      { transform: "none", boxShadow: "0 25px 70px rgba(0,0,0,.55)" },
    ],
    { duration: OPEN_MS, easing: "cubic-bezier(.22, 1, .36, 1)", fill: "both" },
  ).finished.then(() => {
    page.classList.remove("wt-opening");
    page.classList.add("wt-reveal");
    // le lecteur affiche la même image (poster) : le fondu ne se voit pas
    ghost.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 160, fill: "forwards" }).finished.then(() => ghost.remove());
    setTimeout(() => page.classList.remove("wt-reveal"), 600);
  });
}

function load(c: Clip, delay = 0) {
  cur = c;
  stopMix();
  mixReady = false;
  buffers = [];
  const id = ++loadId;
  video.poster = c.thumb ? convertFileSrc(c.thumb) : "";
  video.src = convertFileSrc(c.path);
  applyVolume();   // garde le volume choisi d'un clip à l'autre
  video.playbackRate = 1;
  $("#wt-speed").textContent = "1×";
  // lecture et son lancés après l'effet d'ouverture, pour qu'il reste fluide
  setTimeout(() => { if (id === loadId) video.play().catch(() => {}); }, delay);
  $("#wt-title").textContent = c.name;
  $("#wt-meta").innerHTML = `${esc(relTime(c.mtime))} · ${fmtDur(c.duration)} · ${(c.size / 1e6).toFixed(0)} Mo`;
  $("#wt-tracks").innerHTML = (c.tracks.length ? c.tracks : c.apps)
    .map((t) => `<span class="wt-chip"><i style="background:${trackColor(t)}"></i>${esc(t)}</span>`).join("");
  $("#wt-audio").textContent = c.tracks.length > 1 ? "Son : chargement des pistes…" : "";
  renderList();
  // toutes les pistes son en arrière-plan ; en attendant on entend la première (le jeu)
  if (c.tracks.length > 1) setTimeout(() => {
    if (id !== loadId) return;
    invoke<string[]>("watch_audio", { path: c.path }).then(async (wavs) => {
      if (id !== loadId) return;
      actx ??= new AudioContext();
      if (!master) { master = actx.createGain(); master.connect(actx.destination); }
      const bufs = await Promise.all(wavs.map((w) => fetch(convertFileSrc(w)).then((r) => r.arrayBuffer()).then((b) => actx!.decodeAudioData(b))));
      if (id !== loadId) return;
      buffers = bufs;
      mixReady = true;
      video.muted = true;
      applyVolume();
      if (!video.paused) startMix();
      $("#wt-audio").textContent = `Son : ${bufs.length} pistes`;
    }).catch(() => { if (id === loadId) $("#wt-audio").textContent = ""; });
  }, delay);
}

function trackColor(t: string) {
  const n = t.toLowerCase();
  if (n.includes("fivem") || n.includes("gta")) return "#ff9a3c";
  if (n.includes("discord")) return "#7983f5";
  if (n.includes("micro")) return "#3ddc84";
  return "#9aa3b5";
}

function renderList() {
  const box = $("#wt-list");
  box.innerHTML = "";
  for (const c of list) {
    if (c.path === cur?.path) continue;
    const el = document.createElement("div");
    el.className = "wt-item";
    el.innerHTML = `<div class="wt-th">${c.thumb ? `<img src="${convertFileSrc(c.thumb)}" loading="lazy">` : ""}<span>${fmtDur(c.duration)}</span></div>
      <div class="wt-it"><b></b><small>${esc(relTime(c.mtime))}</small><small>${esc(c.apps.join(", "))}</small></div>`;
    (el.querySelector("b") as HTMLElement).textContent = c.name;
    el.onclick = () => { load(c); $("#page-watch").scrollTo({ top: 0, behavior: "smooth" }); };
    box.append(el);
  }
  if (!box.children.length) box.innerHTML = `<div class="small" style="padding:8px">Pas d'autre clip pour l'instant.</div>`;
}

// ---- mélange audio synchronisé sur la vidéo
function startMix() {
  if (!mixReady || !actx || !master) return;
  stopMix();
  if (actx.state === "suspended") actx.resume();
  const t = video.currentTime;
  for (const b of buffers) {
    if (t >= b.duration) continue;
    const s = actx.createBufferSource();
    s.buffer = b;
    s.playbackRate.value = video.playbackRate;
    s.connect(master);
    s.start(0, t);
    sources.push(s);
  }
}
function stopMix() {
  for (const s of sources) { try { s.stop(); } catch { /* déjà arrêtée */ } s.disconnect(); }
  sources = [];
}
function applyVolume() {
  const v = Number($<HTMLInputElement>("#wt-volr").value);
  const muted = $("#wt-mute").classList.contains("off");
  if (mixReady && master) { master.gain.value = muted ? 0 : v; video.muted = true; }
  else { video.volume = v; video.muted = muted; }
  $("#wt-mute").innerHTML = icon(muted || v === 0 ? "mute" : "volume", 19);
}

// ---- plein écran
async function toggleFull() {
  full = !full;
  document.body.classList.toggle("wt-full", full);
  await getCurrentWindow().setFullscreen(full).catch(() => {});
  $("#wt-fs").innerHTML = icon(full ? "shrink" : "expand", 18);
  wake();
}
function wake() {
  const p = $("#wt-player");
  p.classList.remove("idle");
  clearTimeout(barTimer);
  barTimer = window.setTimeout(() => { if (!video.paused) p.classList.add("idle"); }, 2500);
}

export function viewerOpen() { return !!cur && document.querySelector("#page-watch.on") !== null; }

/** Quitte le lecteur (changement d'onglet ou fermeture). */
export function stopViewer() {
  if (full) toggleFull();
  loadId++;            // annule une lecture ou un son encore en attente
  video?.pause();
  stopMix();
}

export function initViewer(c: Ctx) {
  ctx = c;
  video = $<HTMLVideoElement>("#wt-video");
  const seek = $("#wt-seek");
  const sync = () => {
    const d = video.duration || cur?.duration || 1;
    const p = (video.currentTime / d) * 100;
    $("#wt-fill").style.width = `${p}%`;
    $("#wt-knob").style.left = `${p}%`;
    $("#wt-time").textContent = `${fmtT(video.currentTime)} / ${fmtT(d)}`;
    if (video.buffered.length) $("#wt-buf").style.width = `${(video.buffered.end(video.buffered.length - 1) / d) * 100}%`;
  };
  video.ontimeupdate = sync;
  video.onloadedmetadata = sync;
  const playIcon = () => {
    $("#wt-play").innerHTML = icon(video.paused ? "play" : "pause", 20);
    $("#wt-player").classList.toggle("paused", video.paused);
  };
  video.onplay = () => { playIcon(); startMix(); wake(); };
  video.onpause = () => { playIcon(); stopMix(); wake(); };
  video.onseeked = () => { if (!video.paused) startMix(); };
  video.onratechange = () => { if (!video.paused) startMix(); };
  video.onended = () => { stopMix(); playIcon(); };
  const toggle = () => (video.paused ? video.play() : video.pause());
  video.onclick = toggle;
  $("#wt-big").onclick = toggle;
  video.ondblclick = toggleFull;
  $("#wt-play").onclick = toggle;
  $("#wt-back").onclick = () => (video.currentTime = Math.max(0, video.currentTime - 5));
  $("#wt-fwd").onclick = () => (video.currentTime = Math.min(video.duration, video.currentTime + 5));
  $("#wt-fs").onclick = toggleFull;
  $("#wt-player").onmousemove = wake;
  $("#wt-volr").oninput = applyVolume;
  $("#wt-mute").onclick = () => { $("#wt-mute").classList.toggle("off"); applyVolume(); };
  $("#wt-speed").onclick = () => {
    const i = (SPEEDS.indexOf(video.playbackRate) + 1) % SPEEDS.length;
    video.playbackRate = SPEEDS[i];
    $("#wt-speed").textContent = `${SPEEDS[i]}×`;
  };
  // barre de progression : clic, glisser, aperçu du temps au survol
  const at = (e: MouseEvent) => {
    const r = seek.getBoundingClientRect();
    return Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)) * (video.duration || 0);
  };
  seek.onmousedown = (e) => {
    const mv = (ev: MouseEvent) => { video.currentTime = at(ev); sync(); };
    const up = () => { removeEventListener("mousemove", mv); removeEventListener("mouseup", up); seek.classList.remove("drag"); };
    seek.classList.add("drag");
    addEventListener("mousemove", mv);
    addEventListener("mouseup", up);
    mv(e);
  };
  seek.onmousemove = (e) => {
    const h = $("#wt-hover");
    const r = seek.getBoundingClientRect();
    h.style.left = `${e.clientX - r.left}px`;
    h.textContent = fmtT(at(e));
  };
  // actions
  $("#wt-edit").onclick = () => { if (cur) { stopViewer(); ctx.openEditor(cur.path); } };
  $("#wt-copy").onclick = async () => { if (cur && (await invoke<boolean>("copy_clip", { path: cur.path }))) ctx.toast("Copié : fais Ctrl+V dans Discord"); };
  $("#wt-dir").onclick = () => cur && revealItemInDir(cur.path);
  $("#wt-del").onclick = async () => {
    if (!cur) return;
    const gone = cur;
    const next = list.find((c) => c.path !== gone.path);
    stopViewer();
    video.removeAttribute("src");
    video.load();
    if (await invoke<boolean>("delete_clip", { path: gone.path })) {
      ctx.toast("Mis à la corbeille");
      list = list.filter((c) => c.path !== gone.path);
      ctx.onChanged();
      if (next) load(next); else ctx.go("clips");
    }
  };
  // raccourcis clavier (seulement quand le lecteur est affiché)
  addEventListener("keydown", (e) => {
    if (!viewerOpen() || (e.target as HTMLElement)?.tagName === "INPUT") return;
    const k = e.key;
    if (k === " " || k.toLowerCase() === "k") { e.preventDefault(); toggle(); }
    else if (k === "ArrowLeft") { e.preventDefault(); video.currentTime = Math.max(0, video.currentTime - (e.shiftKey ? 1 : 5)); }
    else if (k === "ArrowRight") { e.preventDefault(); video.currentTime = Math.min(video.duration, video.currentTime + (e.shiftKey ? 1 : 5)); }
    else if (k === ",") { video.pause(); video.currentTime = Math.max(0, video.currentTime - 1 / 60); }
    else if (k === ".") { video.pause(); video.currentTime = Math.min(video.duration, video.currentTime + 1 / 60); }
    else if (k.toLowerCase() === "f") toggleFull();
    else if (k.toLowerCase() === "m") $("#wt-mute").click();
    else if (k === "Escape" && full) { e.preventDefault(); e.stopPropagation(); toggleFull(); }
    else return;
    wake();
  }, true);
}
