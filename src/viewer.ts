// Lecture d'un clip « façon YouTube » : grande vidéo à gauche, autres clips à droite, plein écran.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { icon } from "./icons";
import { fmtDur, relTime, shareDiscord, type Clip } from "./library";
import { trashClip } from "./editor";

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
let speed = 1;
// montage sans copie : passage lu dans l'original, volumes et effets
let range: { a: number; b: number } | null = null;
let vols: number[] = [];
let fxs: any = null;
let fxRaf = 0;
// version IA : l'original joue dessous, la barre montre l'un ou l'autre
let cmp: HTMLVideoElement;
let aiOff = 0;
let cmpRaf = 0;
const cmpOn = () => !!cur?.ai_src && $("#wt-player").classList.contains("cmp");
const t0 = () => range?.a ?? 0;
const tlen = () => (range ? range.b - range.a : video.duration || cur?.duration || 1);

export function watchPageHtml() {
  return `
  <div class="page" id="page-watch">
    <div class="wt">
      <div class="wt-main">
        <div class="wt-player" id="wt-player">
          <div class="wt-stage" id="wt-stage"><video id="wt-video" preload="auto" playsinline></video><video id="wt-cmp" class="wt-cmp" preload="auto" muted playsinline></video><div class="wt-ov" id="wt-ov"></div>
            <div class="wt-split" id="wt-split"><span class="wt-split-tag l">Avant</span><span class="wt-split-tag r">${icon("starfill", 11)} <span>Amélioration IA</span></span>
              <div class="wt-split-line"></div><div class="wt-split-hit" id="wt-split-hit"></div><div class="wt-split-knob" id="wt-split-knob">${icon("chev", 14)}${icon("chev", 14)}</div></div></div>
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
              <button class="wt-b" id="wt-cmpb" style="display:none" title="Comparer avant / après (C)">${icon("layers", 18)}</button>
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
  range = c.recipe ? { a: c.recipe.t_in, b: c.recipe.t_out } : null;
  vols = c.recipe?.volumes ?? [];
  fxs = c.recipe?.effects ?? null;
  $("#wt-ov").innerHTML = (fxs?.blur ?? []).map(() => `<div class="wt-blur"></div>`).join("");
  $("#wt-stage").style.transform = "";
  video.src = convertFileSrc(c.recipe && c.src ? c.src : c.path) + (range ? `#t=${range.a}` : "");
  aiOff = c.ai_t || 0;
  const pl = $("#wt-player");
  if (c.ai_src) {
    cmp.src = convertFileSrc(c.ai_src) + `#t=${aiOff}`;
    pl.classList.add("cmp");
    pl.style.setProperty("--split", "50%");
  } else {
    cmp.removeAttribute("src");
    cmp.load();
    pl.classList.remove("cmp");
  }
  $("#wt-cmpb").style.display = c.ai_src ? "" : "none";
  applyVolume();   // garde le volume choisi d'un clip à l'autre
  speed = 1;
  video.playbackRate = 1;
  $("#wt-speed").textContent = "1×";
  // lecture et son lancés après l'effet d'ouverture, pour qu'il reste fluide
  setTimeout(() => { if (id === loadId) video.play().catch(() => {}); }, delay);
  $("#wt-title").textContent = c.name;
  $("#wt-meta").innerHTML = `${esc(relTime(c.mtime))} · ${fmtDur(c.duration)} · ${c.recipe ? `<span class="recipe-badge inline">${icon("layers", 12)}<span>Montage sans copie</span></span>` : `${(c.size / 1e6).toFixed(0)} Mo`}`;
  $("#wt-tracks").innerHTML = (c.tracks.length ? c.tracks : c.apps)
    .map((t) => `<span class="wt-chip"><i style="background:${trackColor(t)}"></i>${esc(t)}</span>`).join("");
  $("#wt-audio").textContent = c.tracks.length > 1 ? "Son : chargement des pistes…" : "";
  renderList();
  // toutes les pistes son en arrière-plan ; en attendant on entend la première (le jeu)
  if (c.tracks.length > 1) setTimeout(() => {
    if (id !== loadId) return;
    invoke<string[]>("watch_audio", { path: c.recipe && c.src ? c.src : c.path }).then(async (wavs) => {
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
  buffers.forEach((b, i) => {
    if (t >= b.duration) return;
    const s = actx!.createBufferSource();
    s.buffer = b;
    s.playbackRate.value = video.playbackRate;
    const g = actx!.createGain();
    g.gain.value = vols[i] ?? 1;   // volumes du montage
    s.connect(g);
    g.connect(master!);
    s.start(0, t);
    sources.push(s);
  });
}
function stopMix() {
  for (const s of sources) { try { s.stop(); } catch { /* déjà arrêtée */ } s.disconnect(); }
  sources = [];
}
function applyVolume() {
  const v = Number($<HTMLInputElement>("#wt-volr").value);
  const muted = $("#wt-mute").classList.contains("off");
  if (mixReady && master) { master.gain.value = muted ? 0 : v; video.muted = true; }
  else { video.volume = Math.min(1, v * (vols[0] ?? 1)); video.muted = muted; }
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

/** Montage : ralenti, zoom et zones floues pendant la lecture (comme l'aperçu de l'éditeur). */
function applyFx() {
  const t = video.currentTime;
  let rate = speed;
  const sl = fxs?.passage;
  if (sl && t >= sl.a && t <= sl.b) rate *= sl.speed ?? 1;
  if (Math.abs(video.playbackRate - rate) > 1e-3) video.playbackRate = rate;
  // image réellement affichée dans le lecteur (bandes noires exclues)
  const W = video.clientWidth, H = video.clientHeight, vw = video.videoWidth || 16, vh = video.videoHeight || 9;
  const k = Math.min(W / vw, H / vh), cw = vw * k, ch = vh * k, cx0 = (W - cw) / 2, cy0 = (H - ch) / 2;
  const zf = fxs?.zoom;
  let z = 1;
  if (zf && t >= zf.a && t <= zf.b) {
    const r = Math.max(0, Math.min(1, Math.min(t - zf.a, zf.b - t) / 0.35)), e = r * r * (3 - 2 * r);
    z = 1 + ((zf.zoom ?? 1) - 1) * e;
  }
  const st = $("#wt-stage");
  if (z > 1.005) {
    const w = 1 / z, x = Math.max(0, Math.min(1 - w, (zf.cx ?? 0.5) - w / 2)), y = Math.max(0, Math.min(1 - w, (zf.cy ?? 0.5) - w / 2)), kk = 1 - 1 / z;
    st.style.transformOrigin = `${(cx0 + x * cw) / kk}px ${(cy0 + y * ch) / kk}px`;
    st.style.transform = `scale(${z})`;
  } else st.style.transform = "";
  const boxes = $("#wt-ov").children;
  (fxs?.blur ?? []).forEach((b: number[], i: number) => {
    const d = boxes[i] as HTMLElement | undefined;
    if (!d) return;
    const on = t >= (b[4] ?? 0) && t < (b[5] ?? Infinity);
    d.style.display = on ? "" : "none";
    d.style.setProperty("--bl", `${(14 * (b[6] ?? 1)).toFixed(1)}px`);
    Object.assign(d.style, { left: `${cx0 + b[0] * cw}px`, top: `${cy0 + b[1] * ch}px`, width: `${b[2] * cw}px`, height: `${b[3] * ch}px` });
  });
}
function fxLoop() {
  cancelAnimationFrame(fxRaf);
  if (!range) return;
  const step = () => {
    applyFx();
    if (range && video.currentTime >= range.b - 0.01 && !video.paused) { video.pause(); video.currentTime = range.b; }
    if (!video.paused) fxRaf = requestAnimationFrame(step);
  };
  step();
}

/** Quitte le lecteur (changement d'onglet ou fermeture). */
/** Garde l'original (dessous) à la même image que la version IA. */
function syncCmp(force = false) {
  if (!cmpOn()) return;
  const want = video.currentTime + aiOff;
  if (force || Math.abs(cmp.currentTime - want) > (video.paused ? 0.005 : 0.1)) cmp.currentTime = want;
  if (cmp.playbackRate !== video.playbackRate) cmp.playbackRate = video.playbackRate;
  if (video.paused && !cmp.paused) cmp.pause();
  else if (!video.paused && cmp.paused) cmp.play().catch(() => {});
}

export function stopViewer() {
  if (full) toggleFull();
  loadId++;            // annule une lecture ou un son encore en attente
  video?.pause();
  cmp?.pause();
  stopMix();
}

export function initViewer(c: Ctx) {
  ctx = c;
  video = $<HTMLVideoElement>("#wt-video");
  cmp = $<HTMLVideoElement>("#wt-cmp");
  // barre avant / après : glisser la poignée (ou la ligne) sur la vidéo
  const pl = $("#wt-player");
  const dragSplit = (e: PointerEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      const r = $("#wt-stage").getBoundingClientRect();
      const x = Math.max(0, Math.min(100, ((ev.clientX - r.left) / r.width) * 100));
      pl.style.setProperty("--split", `${x}%`);
    };
    move(e);
    el.onpointermove = move;
    el.onpointerup = () => { el.onpointermove = null; el.onpointerup = null; };
  };
  for (const id of ["#wt-split-knob", "#wt-split-hit"]) {
    $(id).addEventListener("pointerdown", dragSplit);
    $(id).addEventListener("click", (e) => e.stopPropagation());
  }
  const toggleCmp = () => {
    if (!cur?.ai_src) return;
    pl.classList.toggle("cmp");
    if (cmpOn()) syncCmp(true); else cmp.pause();
  };
  $("#wt-cmpb").onclick = toggleCmp;
  document.addEventListener("keydown", (e) => {
    if ((e.key === "c" || e.key === "C") && viewerOpen() && !(e.target instanceof HTMLInputElement) && !e.ctrlKey) toggleCmp();
  });
  const loop = () => {
    cancelAnimationFrame(cmpRaf);
    const step = () => { syncCmp(); if (!video.paused) cmpRaf = requestAnimationFrame(step); };
    step();
  };
  video.addEventListener("play", loop);
  video.addEventListener("pause", () => syncCmp(true));
  video.addEventListener("seeked", () => syncCmp(true));
  video.addEventListener("ratechange", () => syncCmp());
  cmp.addEventListener("loadeddata", () => syncCmp(true));
  const seek = $("#wt-seek");
  const sync = () => {
    const d = tlen();
    const cur0 = Math.max(0, Math.min(d, video.currentTime - t0()));
    const p = (cur0 / d) * 100;
    $("#wt-fill").style.width = `${p}%`;
    $("#wt-knob").style.left = `${p}%`;
    $("#wt-time").textContent = `${fmtT(cur0)} / ${fmtT(d)}`;
    if (video.buffered.length) $("#wt-buf").style.width = `${Math.min(100, Math.max(0, (video.buffered.end(video.buffered.length - 1) - t0()) / d) * 100)}%`;
    if (range && video.paused) applyFx();
  };
  video.ontimeupdate = sync;
  video.onloadedmetadata = () => { if (range) video.currentTime = range.a; sync(); };
  const playIcon = () => {
    $("#wt-play").innerHTML = icon(video.paused ? "play" : "pause", 20);
    $("#wt-player").classList.toggle("paused", video.paused);
  };
  video.onplay = () => {
    if (range && video.currentTime >= range.b - 0.05) video.currentTime = range.a;   // fin du montage : on recommence
    playIcon(); startMix(); wake(); fxLoop();
  };
  video.onpause = () => { playIcon(); stopMix(); wake(); };
  video.onseeked = () => { if (!video.paused) startMix(); };
  video.onratechange = () => { if (!video.paused) startMix(); };
  video.onended = () => { stopMix(); playIcon(); };
  const toggle = () => (video.paused ? video.play() : video.pause());
  video.onclick = toggle;
  $("#wt-big").onclick = toggle;
  video.ondblclick = toggleFull;
  $("#wt-play").onclick = toggle;
  const seekTo = (t: number) => { video.currentTime = Math.max(t0(), Math.min(t0() + tlen(), t)); };
  $("#wt-back").onclick = () => seekTo(video.currentTime - 5);
  $("#wt-fwd").onclick = () => seekTo(video.currentTime + 5);
  $("#wt-fs").onclick = toggleFull;
  $("#wt-player").onmousemove = wake;
  $("#wt-volr").oninput = applyVolume;
  $("#wt-mute").onclick = () => { $("#wt-mute").classList.toggle("off"); applyVolume(); };
  $("#wt-speed").onclick = () => {
    const i = (SPEEDS.indexOf(speed) + 1) % SPEEDS.length;
    speed = SPEEDS[i];
    video.playbackRate = speed;
    if (range) applyFx();
    $("#wt-speed").textContent = `${SPEEDS[i]}×`;
  };
  // barre de progression : clic, glisser, aperçu du temps au survol
  const at = (e: MouseEvent) => {
    const r = seek.getBoundingClientRect();
    return t0() + Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)) * tlen();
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
    h.textContent = fmtT(at(e) - t0());
  };
  // actions
  $("#wt-edit").onclick = () => { if (cur) { stopViewer(); ctx.openEditor(cur.path); } };
  $("#wt-copy").onclick = async () => {
    if (!cur) return;
    if (cur.recipe) { const c = cur; stopViewer(); shareDiscord(c); return; }   // montage : l'éditeur prépare la vidéo
    if (await invoke<boolean>("copy_clip", { path: cur.path })) ctx.toast("Copié : fais Ctrl+V dans Discord");
  };
  $("#wt-dir").onclick = () => cur && revealItemInDir(cur.recipe && cur.src ? cur.src : cur.path);
  $("#wt-del").onclick = async () => {
    if (!cur) return;
    const gone = cur;
    const next = list.find((c) => c.path !== gone.path);
    stopViewer();
    video.removeAttribute("src");
    video.load();
    if (await trashClip(gone.path)) {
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
    else if (k === "ArrowLeft") { e.preventDefault(); seekTo(video.currentTime - (e.shiftKey ? 1 : 5)); }
    else if (k === "ArrowRight") { e.preventDefault(); seekTo(video.currentTime + (e.shiftKey ? 1 : 5)); }
    else if (k === ",") { video.pause(); seekTo(video.currentTime - 1 / 60); }
    else if (k === ".") { video.pause(); seekTo(video.currentTime + 1 / 60); }
    else if (k.toLowerCase() === "f") toggleFull();
    else if (k.toLowerCase() === "m") $("#wt-mute").click();
    else if (k === "Escape" && full) { e.preventDefault(); e.stopPropagation(); toggleFull(); }
    else return;
    wake();
  }, true);
}
