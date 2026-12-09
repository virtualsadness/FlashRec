// Bibliothèque : clips, filtres, dossiers, menu clic droit, exports.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { icon } from "./icons";
import { keyLabel } from "./main";

export type Clip = {
  path: string; name: string; size: number; mtime: number; duration: number;
  apps: string[]; tracks: string[]; thumb: string;
};
type Folder = { name: string; count: number };

type Ctx = {
  toast: (t: string, ms?: number) => void;
  cfg: () => Record<string, any>;
  openEditor: (path: string) => void;
  openViewer: (c: Clip, list: Clip[], from: HTMLElement) => void;
};
let ctx: Ctx;

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
export const fmtDur = (s: number) => { s = Math.round(s); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };

export function relTime(ts: number) {
  const d = new Date(ts * 1000), now = new Date();
  const s = (now.getTime() - d.getTime()) / 1000;
  const hm = d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
  if (s < 60) return "à l'instant";
  if (s < 3600) return `il y a ${Math.floor(s / 60)} min`;
  if (d.toDateString() === now.toDateString()) return `aujourd'hui ${hm}`;
  const y = new Date(now); y.setDate(now.getDate() - 1);
  if (d.toDateString() === y.toDateString()) return `hier ${hm}`;
  return `${String(d.getDate()).padStart(2, "0")}/${String(d.getMonth() + 1).padStart(2, "0")} ${hm}`;
}

let curFolder: string | null = null;
let filter = "Tous";
let clips: Clip[] = [];
let exportList: Clip[] = [];
let dragPath: string | null = null;

// ------------------------------------------------------------------ carte
function card(c: Clip, exportMode = false): HTMLElement {
  const el = document.createElement("div");
  el.className = "clip";
  el.dataset.path = c.path;
  el.draggable = !exportMode;
  const sub = relTime(c.mtime) + (c.apps.length && !exportMode ? `  ·  ${c.apps.join(", ")}` : "") + `  ·  ${(c.size / 1e6).toFixed(0)} Mo`;
  el.innerHTML = `
    <div class="th">${c.thumb ? `<img src="${convertFileSrc(c.thumb)}" loading="lazy">` : ""}
      <div class="play">${icon("play", 20)}</div><span class="dur">${c.duration ? fmtDur(c.duration) : ""}</span></div>
    <div class="t">${esc(c.name)}</div><div class="s">${esc(sub)}</div>`;
  if (!c.thumb || !c.duration) {
    invoke<[string, number]>("clip_thumb", { path: c.path }).then(([th, d]) => {
      c.duration = d;
      el.querySelector(".dur")!.textContent = d ? fmtDur(d) : "";
      if (th) {
        c.thumb = th;
        const img = document.createElement("img");
        img.src = convertFileSrc(th) + `?v=${Date.now()}`;
        el.querySelector(".th")!.prepend(img);
      }
    });
  }
  // un clic : lecture ; double-clic : éditeur (ou copie pour un export)
  let clickTimer = 0;
  el.onclick = (e) => {
    if ((e.target as HTMLElement).closest("input")) return;
    clearTimeout(clickTimer);
    clickTimer = window.setTimeout(() => ctx.openViewer(c, exportMode ? exportList : clips, el.querySelector(".th") as HTMLElement), 230);
  };
  el.ondblclick = () => { clearTimeout(clickTimer); exportMode ? copyFile(c.path, "Copié : fais Ctrl+V dans Discord") : ctx.openEditor(c.path); };
  el.oncontextmenu = (e) => { e.preventDefault(); clipMenu(e, c, exportMode); };
  el.ondragstart = (e) => {
    dragPath = c.path;
    e.dataTransfer!.effectAllowed = "copy";
    e.dataTransfer!.setData("text/plain", c.path);
    document.body.classList.add("dragging");
  };
  el.ondragend = () => { dragPath = null; document.body.classList.remove("dragging"); };
  return el;
}

async function copyFile(path: string, msg = "Copié") {
  if (await invoke<boolean>("copy_clip", { path })) ctx.toast(msg);
}

// ------------------------------------------------------------------ menus
export function menu(x: number, y: number, items: ([string, string, () => void, boolean?] | "-")[]) {
  document.querySelector(".ctx")?.remove();
  const m = document.createElement("div");
  m.className = "ctx";
  for (const it of items) {
    if (it === "-") { m.append(document.createElement("hr")); continue; }
    const [ic, label, fn, danger] = it;
    const b = document.createElement("button");
    b.innerHTML = `${icon(ic, 16)}<span>${label}</span>`;
    if (danger) b.classList.add("danger");
    b.onclick = () => { m.remove(); fn(); };
    m.append(b);
  }
  document.body.append(m);
  m.style.left = `${Math.min(x, innerWidth - m.offsetWidth - 8)}px`;
  m.style.top = `${Math.min(y, innerHeight - m.offsetHeight - 8)}px`;
  setTimeout(() => {
    const close = (e: Event) => { if (!m.contains(e.target as Node)) { m.remove(); removeEventListener("mousedown", close, true); } };
    addEventListener("mousedown", close, true);
  });
}

function clipMenu(e: MouseEvent, c: Clip, exportMode: boolean) {
  const items: ([string, string, () => void, boolean?] | "-")[] = [];
  if (!exportMode) {
    items.push(["edit", "Éditer / envoyer", () => ctx.openEditor(c.path)]);
    items.push(["edit", "Renommer", () => renameClip(c)]);
  }
  items.push(["copy", "Copier le fichier", () => copyFile(c.path)]);
  items.push(["folder", "Afficher dans l'explorateur", () => revealItemInDir(c.path)]);
  items.push("-");
  items.push(["trash", "Mettre à la corbeille", async () => {
    if (await invoke<boolean>("delete_clip", { path: c.path })) { ctx.toast("Mis à la corbeille"); refreshAll(); }
  }, true]);
  menu(e.clientX, e.clientY, items);
}

function renameClip(c: Clip) {
  const el = document.querySelector<HTMLElement>(`.clip[data-path="${CSS.escape(c.path)}"] .t`);
  if (!el) return;
  const inp = document.createElement("input");
  inp.className = "rename";
  inp.value = c.name;
  el.replaceWith(inp);
  inp.focus();
  inp.select();
  let done = false;
  const finish = async (ok: boolean) => {
    if (done) return;
    done = true;
    if (ok && inp.value.trim() && inp.value.trim() !== c.name) {
      try { await invoke("rename_clip", { path: c.path, name: inp.value }); } catch (e) { ctx.toast(String(e)); }
    }
    refreshClips();
  };
  inp.onkeydown = (e) => { if (e.key === "Enter") finish(true); if (e.key === "Escape") finish(false); e.stopPropagation(); };
  inp.onblur = () => finish(true);
}

// ------------------------------------------------------------------ dossiers
function folderTile(f: Folder): HTMLElement {
  const el = document.createElement("div");
  el.className = "folder";
  el.title = `${f.name} · ${f.count} clip${f.count > 1 ? "s" : ""}\nGlisse un clip ici pour l'y copier`;
  el.innerHTML = `${icon("folder", 18)}<b>${esc(f.name)}</b><span class="small">${f.count}</span>`;
  el.onclick = () => openFolder(f.name);
  el.ondragover = (e) => { if (dragPath) { e.preventDefault(); el.classList.add("hot"); } };
  el.ondragleave = () => el.classList.remove("hot");
  el.ondrop = async (e) => {
    e.preventDefault();
    el.classList.remove("hot");
    if (!dragPath) return;
    try {
      await invoke("copy_to_folder", { path: dragPath, folder: f.name });
      ctx.toast(`Copié dans « ${f.name} »`);
      refreshFolders();
    } catch (err) { ctx.toast(String(err)); }
  };
  el.oncontextmenu = (e) => {
    e.preventDefault();
    menu(e.clientX, e.clientY, [
      ["folder", "Ouvrir", () => openFolder(f.name)],
      ["edit", "Renommer", () => renameFolder(el, f)],
      ["folder", "Afficher dans l'explorateur", async () => openPath(await invoke<string>("clips_dir") + "\\" + f.name)],
      "-",
      ["trash", "Mettre le dossier à la corbeille", async () => {
        const n = f.count ? ` avec ses ${f.count} clips` : "";
        if (!confirm(`Mettre le dossier « ${f.name} » à la corbeille${n} ?\nLes originaux dans Mes clips ne sont pas touchés.`)) return;
        await invoke("delete_folder", { name: f.name });
        refreshFolders();
      }, true],
    ]);
  };
  return el;
}

function renameFolder(el: HTMLElement, f: Folder) {
  const inp = document.createElement("input");
  inp.className = "rename";
  inp.value = f.name;
  el.replaceChildren(inp);
  inp.focus();
  inp.select();
  let done = false;
  const finish = async (ok: boolean) => {
    if (done) return;
    done = true;
    if (ok && inp.value.trim() && inp.value.trim() !== f.name) {
      try { await invoke("rename_folder", { old: f.name, new: inp.value }); } catch (e) { ctx.toast(String(e)); }
    }
    refreshFolders();
  };
  inp.onclick = (e) => e.stopPropagation();
  inp.onkeydown = (e) => { if (e.key === "Enter") finish(true); if (e.key === "Escape") finish(false); e.stopPropagation(); };
  inp.onblur = () => finish(true);
}

function newFolderTile(): HTMLElement {
  const el = document.createElement("div");
  el.className = "folder new";
  el.title = "Nouveau dossier";
  el.innerHTML = icon("plus", 16);
  el.onclick = () => {
    if (el.querySelector("input")) return;
    const inp = document.createElement("input");
    inp.placeholder = "Nom du dossier, puis Entrée";
    el.classList.add("editing");
    el.append(inp);
    inp.focus();
    let done = false;
    const finish = async (ok: boolean) => {
      if (done) return;
      done = true;
      if (ok && inp.value.trim()) {
        try { await invoke("create_folder", { name: inp.value }); } catch (e) { ctx.toast(String(e)); }
      }
      refreshFolders();
    };
    inp.onkeydown = (e) => { if (e.key === "Enter") finish(true); if (e.key === "Escape") finish(false); e.stopPropagation(); };
    inp.onblur = () => finish(false);
  };
  return el;
}

async function refreshFolders() {
  const box = document.querySelector("#folders")!;
  const folders = await invoke<Folder[]>("list_folders");
  box.replaceChildren(...folders.map(folderTile), newFolderTile());
  (box as HTMLElement).style.display = curFolder ? "none" : "";
}

function openFolder(name: string | null) {
  curFolder = name;
  filter = "Tous";
  document.querySelector("#clips-title")!.textContent = name ?? "Mes clips";
  document.querySelector("#clips-sub")!.textContent = name
    ? "Copies rangées dans ce dossier · Échap pour revenir"
    : "Double-clic pour couper, régler le son et envoyer · glisse un clip sur un dossier pour l'y copier";
  (document.querySelector("#btn-up") as HTMLElement).style.display = name ? "" : "none";
  refreshAll();
}

// ------------------------------------------------------------------ liste
function applyFilter() {
  const q = (document.querySelector<HTMLInputElement>("#search")!.value || "").trim().toLowerCase();
  const today = new Date().toDateString();
  document.querySelectorAll<HTMLElement>("#grid .clip").forEach((el) => {
    const c = clips.find((x) => x.path === el.dataset.path)!;
    let ok = !q || c.name.toLowerCase().includes(q) || c.apps.join(" ").toLowerCase().includes(q);
    if (filter === "Aujourd'hui") ok &&= new Date(c.mtime * 1000).toDateString() === today;
    else if (filter !== "Tous") ok &&= c.apps.includes(filter);
    el.style.display = ok ? "" : "none";
  });
}

function buildChips() {
  filter = "Tous"; // filtres retirés : seule la recherche trie les clips
}

export async function refreshClips() {
  clips = await invoke<Clip[]>("list_clips", { folder: curFolder });
  const grid = document.querySelector("#grid")!;
  grid.replaceChildren(...clips.map((c) => card(c)));
  const empty = document.querySelector<HTMLElement>("#clips-empty")!;
  empty.style.display = clips.length ? "none" : "";
  empty.innerHTML = curFolder
    ? "Ce dossier est vide.<br>Retourne dans Mes clips et glisse un clip sur ce dossier."
    : `Aucun clip pour l'instant.<br>En jeu, appuie sur <b>${esc(keyLabel(ctx.cfg().hotkey))}</b> : les dernières secondes arrivent ici.`;
  buildChips();
  applyFilter();
  if (!curFolder) {
    const total = clips.reduce((a, c) => a + c.size, 0);
    document.querySelector("#disk")!.textContent = `${clips.length} clip${clips.length > 1 ? "s" : ""} · ${total >= 1e9 ? (total / 1e9).toFixed(1) + " Go" : Math.round(total / 1e6) + " Mo"}`;
  }
}

export async function refreshExports() {
  const list = await invoke<Clip[]>("list_clips", { folder: "Exports" });
  exportList = list;
  const grid = document.querySelector("#exp-grid")!;
  grid.replaceChildren(...list.map((c) => card(c, true)));
  document.querySelector<HTMLElement>("#exp-empty")!.style.display = list.length ? "none" : "";
}

export function refreshAll() {
  refreshClips();
  refreshFolders();
}

export function clipsPageHtml() {
  return `
    <div class="page" id="page-clips">
      <div class="head">
        <button class="iconbtn" id="btn-up" title="Revenir à Mes clips (Échap)" style="display:none">${icon("back", 18)}</button>
        <div class="titles"><h1 id="clips-title">Mes clips</h1><div class="sub" id="clips-sub" style="display:none"></div></div>
        <div class="search">${icon("search", 16)}<input id="search" placeholder="Rechercher un clip"></div>
        <button class="iconbtn" id="btn-clipsdir" title="Ouvrir le dossier des clips">${icon("folder", 18)}</button>
      </div>
      <div id="folders" class="folders"></div>
      <div id="grid" class="grid"></div>
      <div id="clips-empty" class="empty" style="display:none"></div>
    </div>
    <div class="page" id="page-exports">
      <div class="head">
        <div class="titles"><h1>Exports</h1><div class="sub">Double-clic = copier le fichier, puis Ctrl+V dans Discord</div></div>
        <button class="btn" id="btn-expdir">${icon("folder", 16)}<span>Ouvrir le dossier</span></button>
      </div>
      <div id="exp-grid" class="grid"></div>
      <div id="exp-empty" class="empty">Rien d'exporté pour l'instant.<br>Ouvre un clip, coupe-le, puis « Envoyer sur Discord ».</div>
    </div>`;
}

export function initLibrary(c: Ctx) {
  ctx = c;
  openFolder(null);
  refreshExports();
  document.querySelector<HTMLInputElement>("#search")!.oninput = applyFilter;
  (document.querySelector("#btn-up") as HTMLElement).onclick = () => openFolder(null);
  (document.querySelector("#btn-clipsdir") as HTMLElement).onclick = async () => openPath(await invoke<string>("clips_dir"));
  (document.querySelector("#btn-expdir") as HTMLElement).onclick = async () => {
    const dir = (await invoke<string>("clips_dir")) + "\\Exports";
    openPath(dir).catch(() => ctx.toast("Aucun export pour l'instant."));
  };
  addEventListener("keydown", (e) => {
    if (e.key === "Escape" && curFolder && document.querySelector("#page-clips.on")) openFolder(null);
  });
  // mise à jour des « il y a 3 min »
  setInterval(() => document.querySelector("#page-clips.on") && !document.querySelector(".clip input") && refreshClips(), 60_000);
}
