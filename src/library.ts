// Bibliothèque : clips, filtres, dossiers, menu clic droit, exports.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { sendToChannel, dialog, _ed, isChannelLink, openChannelWith, trashClip } from "./editor";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { icon } from "./icons";
import { tr } from "./i18n";
import { keyLabel } from "./main";

export type Clip = {
  path: string; name: string; size: number; mtime: number; duration: number;
  apps: string[]; tracks: string[]; thumb: string; fav: boolean;
  /** montage sans copie : sa recette et l'original qu'il lit */
  recipe?: { t_in: number; t_out: number; volumes: number[]; effects: any } | null; src?: string;
  /** version améliorée par l'IA : l'original et l'heure de l'original où elle commence */
  ai_src?: string; ai_t?: number;
};
type Folder = { name: string; count: number; size: number };

type Ctx = {
  toast: (t: string, ms?: number) => void;
  cfg: () => Record<string, any>;
  openEditor: (path: string) => void;
  go: (id: string) => void;
  onGroup: () => void;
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
let groups: Folder[] = [];
let filter = "Tous";
let clips: Clip[] = [];
let exportList: Clip[] = [];
let dragPath: string | null = null;
let picked: string[] = []; // clips choisis pour l'assemblage, dans l'ordre
let picking = false;

// ------------------------------------------------------------------ carte
function card(c: Clip, exportMode = false): HTMLElement {
  const el = document.createElement("div");
  el.className = "clip";
  el.dataset.path = c.path;
  el.draggable = !exportMode;
  const sub = relTime(c.mtime) + (c.apps.length && !exportMode ? `  ·  ${c.apps.join(", ")}` : "") + (c.recipe ? "  ·  Montage sans copie" : `  ·  ${(c.size / 1e6).toFixed(0)} Mo`);
  el.innerHTML = `
    <div class="th">${c.thumb ? `<img src="${convertFileSrc(c.thumb)}" loading="lazy">` : ""}
      <div class="play">${icon("play", 20)}</div><span class="dur">${c.duration ? fmtDur(c.duration) : ""}</span>
      ${c.ai_src ? `<span class="recipe-badge ai-badge" title="Amélioration IA : ouvre-la pour comparer avant / après">${icon("starfill", 11)}<span>IA</span></span>` : ""}
      ${c.recipe ? `<span class="recipe-badge" title="Montage sans copie : il lit l'original, il ne prend presque pas de place">${icon("layers", 12)}<span>Montage</span></span>` : ""}
      ${exportMode ? "" : `<button class="fav${c.fav ? " on" : ""}" title="${c.fav ? "Retirer des favoris" : "Favori : jamais supprimé par le nettoyage automatique"}">${icon(c.fav ? "starfill" : "star", 16)}</button>`}
      <div class="pick"><b></b></div></div>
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
  el.querySelector<HTMLElement>(".fav")?.addEventListener("click", (e) => { e.stopPropagation(); toggleFav(c); });
  el.querySelector<HTMLElement>(".fav")?.addEventListener("dblclick", (e) => e.stopPropagation());
  let clickTimer = 0;
  el.onclick = (e) => {
    if ((e.target as HTMLElement).closest("input")) return;
    if (!exportMode && (picking || e.ctrlKey)) { togglePick(c.path); return; }
    clearTimeout(clickTimer);
    clickTimer = window.setTimeout(() => ctx.openViewer(c, exportMode ? exportList : clips, el.querySelector(".th") as HTMLElement), 230);
  };
  el.ondblclick = () => { clearTimeout(clickTimer); if (picking) return; exportMode ? copyFile(c.path, "Copié : fais Ctrl+V dans Discord") : ctx.openEditor(c.path); };
  el.oncontextmenu = (e) => { e.preventDefault(); clipMenu(e, c, exportMode); };
  el.ondragstart = (e) => {
    dragPath = c.path;
    e.dataTransfer!.effectAllowed = "move";
    e.dataTransfer!.setData("text/plain", c.path);
    document.body.classList.add("dragging");
  };
  el.ondragend = () => { dragPath = null; document.body.classList.remove("dragging"); };
  return el;
}

/** Copie le clip pour le coller dans Discord ; trop lourd (ou montage) : l'éditeur le prépare d'abord sous la limite. */
export async function shareDiscord(c: Clip) {
  const limit = (Number(ctx.cfg().discord_limit_mb) || 10) * 1e6 * 0.98;
  if (!c.recipe && c.size <= limit) {
    if (isChannelLink(ctx.cfg().discord_webhook ?? "")) return openChannelWith(c.path, ctx.toast);
    return copyFile(c.path, "Copié : fais Ctrl+V dans Discord");
  }
  ctx.openEditor(c.path);
  for (let i = 0; i < 150; i++) {
    await new Promise((r) => setTimeout(r, 100));
    const b = document.querySelector<HTMLButtonElement>("#ed-discord");
    if (b && _ed()?.info && !b.disabled) { b.click(); return; }
  }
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
    items.push([c.fav ? "star" : "starfill", c.fav ? "Retirer des favoris" : "Mettre en favori", () => toggleFav(c)]);
    items.push(["folder", "Ranger dans un groupe…", () => groupMenu(e, c)]);
    items.push(["layers", "Assembler avec d'autres clips…", () => { startPicking(); togglePick(c.path); }]);
  }
  items.unshift(["discord", "Partager sur Discord (Ctrl+V)", () => shareDiscord(c)]);
  if (!c.recipe && !c.ai_src) items.push(["starfill", "Améliorer avec l'IA (4K)", () => aiFromMenu(c)]);
  const target = ctx.cfg().discord_webhook ?? "";
  if (c.recipe) {
    items.push(["film", "Transformer en vraie vidéo", () => bake(c)]);
    items.push(["folder", "Afficher l'original dans l'explorateur", () => revealItemInDir(c.src || c.path)]);
  } else {
    if (target && !isChannelLink(target)) items.push(["send", "Envoyer dans le salon Discord", () => sendToChannel(c.path, ctx.toast)]);
    items.push(["copy", "Copier le fichier", () => copyFile(c.path)]);
    items.push(["folder", "Afficher dans l'explorateur", () => revealItemInDir(c.path)]);
  }
  items.push("-");
  items.push(["trash", "Mettre à la corbeille", async () => {
    if (await trashClip(c.path)) { ctx.toast("Mis à la corbeille"); refreshAll(); }
  }, true]);
  menu(e.clientX, e.clientY, items);
}

/** Amélioration IA : l'éditeur s'ouvre sur le clip et propose de lancer l'IA. */
async function aiFromMenu(c: Clip) {
  ctx.openEditor(c.path);
  for (let i = 0; i < 150; i++) {
    await new Promise((r) => setTimeout(r, 100));
    const b = document.querySelector<HTMLButtonElement>("#ed-ai");
    if (b && _ed()?.info && !b.disabled) {
      if (b.style.display === "none") { ctx.toast("Ce clip est déjà en très haute définition"); return; }
      b.click();
      return;
    }
  }
}

/** Montage → vraie vidéo (prend alors de la place). */
async function bake(c: Clip) {
  ctx.toast("Création de la vidéo du montage…", 10000);
  try {
    await invoke<string>("bake_recipe", { path: c.path });
    ctx.toast("Le montage est maintenant une vraie vidéo");
    refreshAll();
  } catch (e) { dialog("Impossible", String(e), [["ok", "OK", true]]); }
}

async function toggleFav(c: Clip) {
  c.fav = !c.fav;
  await invoke("set_favorite", { path: c.path, on: c.fav });
  ctx.toast(c.fav ? "Ajouté aux favoris : il ne sera jamais supprimé automatiquement" : "Retiré des favoris");
  refreshClips();
}

// ------------------------------------------------------------------ assembler plusieurs clips
function startPicking() {
  picking = true;
  picked = [];
  document.body.classList.add("picking");
  updatePicks();
}

function stopPicking() {
  picking = false;
  picked = [];
  document.body.classList.remove("picking");
  updatePicks();
}

function togglePick(path: string) {
  if (!picking) startPicking();
  const i = picked.indexOf(path);
  if (i >= 0) picked.splice(i, 1); else picked.push(path);
  updatePicks();
}

function updatePicks() {
  document.querySelectorAll<HTMLElement>("#grid .clip").forEach((el) => {
    const i = picked.indexOf(el.dataset.path!);
    el.classList.toggle("picked", i >= 0);
    el.querySelector(".pick b")!.textContent = i >= 0 ? String(i + 1) : "";
  });
  const bar = document.querySelector<HTMLElement>("#pickbar");
  if (!bar) return;
  bar.querySelector<HTMLElement>("#pick-n")!.innerHTML = picked.length < 2
    ? "<span>Clique sur les clips à assembler, dans l'ordre</span>"
    : `<b>${picked.length}</b> <span>clips, dans l'ordre des numéros</span>`;
  bar.querySelector<HTMLButtonElement>("#pick-go")!.disabled = picked.length < 2;
}

async function runMontage() {
  if (picked.length < 2) return;
  const bar = document.querySelector<HTMLElement>("#pickbar")!;
  const btns = bar.querySelectorAll<HTMLButtonElement>("button");
  btns.forEach((b) => (b.disabled = true));
  const label = bar.querySelector<HTMLElement>("#pick-n")!;
  const un = await listen<{ pct: number; text: string }>("job-progress", (e) => (label.textContent = `${e.payload.text} ${e.payload.pct} %`));
  try {
    const out = await invoke<string>("make_montage", { paths: picked });
    stopPicking();
    ctx.toast("Montage prêt : il est dans Mes clips");
    await refreshClips();
    document.querySelector(`.clip[data-path="${CSS.escape(out)}"]`)?.scrollIntoView({ behavior: "smooth", block: "center" });
  } catch (e) {
    if (!String(e).includes("annulé")) dialog("Assemblage impossible", String(e), [["ok", "OK", true]]);
    updatePicks();
  } finally {
    un();
    btns.forEach((b) => (b.disabled = false));
    updatePicks();
  }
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

// ------------------------------------------------------------------ groupes (menu de gauche)
/** Demande un nom de groupe ("" si annulé). */
async function askName(title: string, value: string, ok: string): Promise<string> {
  let name = value;
  const p = dialog(title, `<input class="grp-name" maxlength="60" placeholder="Nom du groupe">`, [["cancel", "Annuler"], ["ok", ok, true]]);
  const inp = document.querySelector<HTMLInputElement>(".grp-name")!;
  inp.value = value;
  inp.oninput = () => (name = inp.value);
  inp.onkeydown = (e) => { if (e.key === "Enter") inp.closest(".modal")!.querySelector<HTMLButtonElement>(".btn.primary")!.click(); };
  inp.focus();
  inp.select();
  return (await p) === "ok" ? name.trim() : "";
}

/** Nouveau groupe ; avec un clip, il y est rangé aussitôt. */
async function newGroup(path?: string) {
  const name = await askName("Nouveau groupe", "", "Créer");
  if (!name) return;
  try {
    const made = await invoke<string>("create_folder", { name });
    if (path) await moveTo(path, made);
    else refreshFolders();
  } catch (e) { ctx.toast(String(e)); }
}

/** Range un clip dans un groupe, ou le remet dans Mes clips (null). */
async function moveTo(path: string, group: string | null) {
  try {
    await invoke("move_clip", { path, folder: group });
    ctx.toast(group ? `${tr("Rangé dans") ?? "Rangé dans"} « ${group} »` : "Remis dans Mes clips");
  } catch (e) { ctx.toast(String(e)); }
  refreshAll();
}

function groupMenu(e: MouseEvent, c: Clip) {
  const others = groups.filter((g) => g.name !== curFolder);
  menu(e.clientX, e.clientY, [
    ...(curFolder ? [["clips", "Remettre dans Mes clips", () => moveTo(c.path, null)], "-"] as any[] : []),
    ...others.map((g) => ["folder", esc(g.name), () => moveTo(c.path, g.name)] as [string, string, () => void]),
    ["plus", "Nouveau groupe…", () => newGroup(c.path)],
  ]);
}

/** Un clip glissé sur cet élément va dans `group` (null = Mes clips). */
function dropTarget(el: HTMLElement, group: string | null) {
  el.ondragover = (e) => { if (dragPath && curFolder !== group) { e.preventDefault(); el.classList.add("hot"); } };
  el.ondragleave = () => el.classList.remove("hot");
  el.ondrop = (e) => {
    e.preventDefault();
    el.classList.remove("hot");
    if (dragPath && curFolder !== group) moveTo(dragPath, group);
  };
}

async function removeGroup(f: Folder) {
  const c = f.count
    ? await dialog("Supprimer le groupe", `<b>${esc(f.name)}</b> · ${f.count}<br><br><span>Ses clips ne sont rangés que dans ce groupe. Que veux-tu en faire ?</span>`,
      [["cancel", "Annuler"], ["all", "Tout mettre à la corbeille"], ["keep", "Les remettre dans Mes clips", true]])
    : "keep";
  if (c !== "keep" && c !== "all") return;
  const list = await invoke<Clip[]>("list_clips", { folder: f.name });
  try {
    // montages d'abord : un original n'est plus « utilisé » par eux ensuite
    for (const x of [...list].sort((a, b) => Number(!!b.recipe) - Number(!!a.recipe))) {
      if (c === "keep") await invoke("move_clip", { path: x.path, folder: null });
      else if (!(await trashClip(x.path))) { refreshAll(); return; }
    }
    await invoke("delete_folder", { name: f.name });
  } catch (e) { ctx.toast(String(e)); }
  if (curFolder === f.name) openFolder(null);
  else refreshAll();
}

function groupItem(f: Folder): HTMLElement {
  const el = document.createElement("button");
  el.className = "nav nav-group";
  el.dataset.group = f.name;
  el.dataset.tip = f.name;
  el.title = "Glisse un clip ici pour le ranger · clic droit pour renommer ou supprimer";
  el.innerHTML = `${icon("folder", 19)}<span class="g-name" data-no-tr></span><span class="g-n">${f.count}</span>`;
  el.querySelector(".g-name")!.textContent = f.name;
  el.onclick = () => { openFolder(f.name); ctx.go("clips"); };
  dropTarget(el, f.name);
  el.oncontextmenu = (e) => {
    e.preventDefault();
    menu(e.clientX, e.clientY, [
      ["folder", "Ouvrir", () => el.click()],
      ["edit", "Renommer", async () => {
        const name = await askName("Renommer le groupe", f.name, "Renommer");
        if (!name || name === f.name) return;
        try {
          const n = await invoke<string>("rename_folder", { old: f.name, new: name });
          if (curFolder === f.name) openFolder(n); else refreshAll();
        } catch (err) { ctx.toast(String(err)); }
      }],
      ["folder", "Afficher dans l'explorateur", async () => openPath(await invoke<string>("clips_dir") + "\\" + f.name)],
      "-",
      ["trash", "Supprimer le groupe", () => removeGroup(f), true],
    ]);
  };
  return el;
}

async function refreshFolders() {
  groups = await invoke<Folder[]>("list_folders");
  const list = document.querySelector("#nav-groups")!;
  list.replaceChildren(...groups.map(groupItem));
  if (!groups.length) {
    const add = document.createElement("button");
    add.className = "nav g-empty";
    add.dataset.tip = "Nouveau groupe";
    add.innerHTML = `${icon("plus", 19)}<span>Nouveau groupe</span>`;
    add.onclick = () => newGroup();
    list.append(add);
  }
  markGroups();
  // place prise : Mes clips + tous les groupes
  const root = curFolder ? await invoke<Clip[]>("list_clips", { folder: null }) : clips;
  const n = root.length + groups.reduce((a, g) => a + g.count, 0);
  const total = root.reduce((a, c) => a + c.size, 0) + groups.reduce((a, g) => a + g.size, 0);
  document.querySelector("#disk")!.textContent = `${n} clip${n > 1 ? "s" : ""} · ${total >= 1e9 ? (total / 1e9).toFixed(1) + " Go" : Math.round(total / 1e6) + " Mo"}`;
}

/** Entrée active du menu : le groupe ouvert, sinon Mes clips. */
export function markGroups() {
  const on = !!document.querySelector("#page-clips.on");
  document.querySelector('.nav[data-page="clips"]')?.classList.toggle("on", on && !curFolder);
  document.querySelectorAll<HTMLElement>(".nav-group").forEach((b) => b.classList.toggle("on", on && b.dataset.group === curFolder));
}
export const currentGroup = () => curFolder;

export function openFolder(name: string | null) {
  curFolder = name;
  filter = "Tous";
  document.querySelector("#clips-title")!.textContent = name ?? "Mes clips";
  (document.querySelector("#btn-up") as HTMLElement).style.display = name ? "" : "none";
  markGroups();
  ctx.onGroup();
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
    ? "Ce groupe est vide.<br>Va dans Mes clips et glisse un clip sur le groupe, dans le menu de gauche."
    : `Aucun clip pour l'instant.<br>En jeu, appuie sur <b>${esc(keyLabel(ctx.cfg().hotkey))}</b> : les dernières secondes arrivent ici.`;
  buildChips();
  applyFilter();
  updatePicks();
}

export async function refreshExports() {
  const list = await invoke<Clip[]>("list_clips", { folder: "Exports" });
  exportList = list;
  const grid = document.querySelector("#exp-grid")!;
  grid.replaceChildren(...list.map((c) => card(c, true)));
  document.querySelector<HTMLElement>("#exp-empty")!.style.display = list.length ? "none" : "";
}

export async function refreshAll() {
  await refreshClips();
  await refreshFolders();
}

export function clipsPageHtml() {
  return `
    <div class="page" id="page-clips">
      <div class="head">
        <button class="iconbtn" id="btn-up" title="Revenir à Mes clips (Échap)" style="display:none">${icon("back", 18)}</button>
        <div class="titles"><h1 id="clips-title">Mes clips</h1></div>
        <div class="search">${icon("search", 16)}<input id="search" placeholder="Rechercher un clip"></div>
        <button class="btn" id="btn-newgroup" style="margin:0">${icon("plus", 15)}<span>Nouveau groupe</span></button>
        <button class="iconbtn" id="btn-clipsdir" title="Ouvrir le dossier des clips">${icon("folder", 18)}</button>
      </div>
      <div id="grid" class="grid"></div>
      <div id="clips-empty" class="empty" style="display:none"></div>
      <div id="pickbar">${icon("layers", 18)}<span id="pick-n"></span>
        <button class="btn primary" id="pick-go">${icon("layers", 16)}<span>Assembler</span></button>
        <button class="btn ghost" id="pick-cancel">Annuler</button></div>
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
  (document.querySelector("#pick-go") as HTMLElement).onclick = runMontage;
  (document.querySelector("#pick-cancel") as HTMLElement).onclick = async () => {
    if (document.querySelector<HTMLButtonElement>("#pick-go")!.disabled && picked.length >= 2) await invoke("cancel_job");
    stopPicking();
  };
  (document.querySelector("#btn-clipsdir") as HTMLElement).onclick = async () => openPath((await invoke<string>("clips_dir")) + (curFolder ? "\\" + curFolder : ""));
  (document.querySelector("#btn-newgroup") as HTMLElement).onclick = () => newGroup();
  (document.querySelector("#grp-add") as HTMLElement).onclick = () => newGroup();
  dropTarget(document.querySelector('.nav[data-page="clips"]') as HTMLElement, null);
  (document.querySelector("#btn-expdir") as HTMLElement).onclick = async () => {
    const dir = (await invoke<string>("clips_dir")) + "\\Exports";
    openPath(dir).catch(() => ctx.toast("Aucun export pour l'instant."));
  };
  addEventListener("keydown", (e) => {
    if (e.key === "Escape" && picking) { stopPicking(); return; }
    if (e.key === "Escape" && curFolder && document.querySelector("#page-clips.on")) openFolder(null);
  });
  // mise à jour des « il y a 3 min »
  setInterval(() => document.querySelector("#page-clips.on") && !document.querySelector(".clip input") && refreshClips(), 60_000);
}
