// Page « Captures d'écran » : galerie des captures (F10), aperçu en grand, copier / afficher / supprimer.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { icon } from "./icons";
import { menu, relTime } from "./library";

type Cap = { path: string; name: string; mtime: number; size: number };
let toast: (t: string) => void;
let caps: Cap[] = [];
let viewing = -1;

export function capturesPageHtml() {
  return `
    <div class="page" id="page-captures">
      <div class="head">
        <div class="titles"><h1>Captures d'écran</h1><div class="sub" id="cap-sub"></div></div>
        <button class="btn" id="cap-shot" style="margin:0">${icon("camera", 16)}<span>Prendre une capture</span></button>
        <button class="iconbtn" id="cap-dir" title="Ouvrir le dossier des captures">${icon("folder", 18)}</button>
      </div>
      <div class="cap-grid" id="cap-grid"></div>
    </div>`;
}

export async function refreshCaptures() {
  caps = await invoke<Cap[]>("list_captures");
  const grid = document.querySelector<HTMLElement>("#cap-grid");
  if (!grid) return;
  const sub = document.querySelector("#cap-sub")!;
  sub.textContent = caps.length
    ? `${caps.length} capture${caps.length > 1 ? "s" : ""} · clic pour agrandir · clic droit pour copier ou supprimer`
    : "";
  grid.innerHTML = "";
  if (!caps.length) {
    grid.innerHTML = `<div class="pz-empty">Aucune capture pour l'instant.<br>Appuie sur <b>F10</b> en jeu : l'image arrive ici et est copiée tout de suite (Ctrl+V dans Discord).</div>`;
    return;
  }
  caps.forEach((c, i) => {
    const el = document.createElement("div");
    el.className = "cap";
    el.innerHTML = `<div class="cap-img"><img loading="lazy" src="${convertFileSrc(c.path)}" alt=""></div>
      <div class="cap-meta"><b></b><span>${relTime(c.mtime)}</span></div>`;
    (el.querySelector("b") as HTMLElement).textContent = c.name;
    el.onclick = () => openViewer(i);
    el.oncontextmenu = (e) => { e.preventDefault(); menu(e.clientX, e.clientY, actions(c)); };
    grid.append(el);
  });
}

function actions(c: Cap): ([string, string, () => void, boolean?] | "-")[] {
  return [
    ["copy", "Copier (Ctrl+V dans Discord)", () => copy(c)],
    ["folder", "Afficher dans l'explorateur", () => revealItemInDir(c.path)],
    "-",
    ["trash", "Mettre à la corbeille", () => remove(c), true],
  ];
}

async function copy(c: Cap) {
  if (await invoke<boolean>("copy_capture", { path: c.path })) toast("Capture copiée : Ctrl+V pour la coller");
}

async function remove(c: Cap) {
  try {
    await invoke("delete_capture", { path: c.path });
    toast("Capture mise à la corbeille");
    closeViewer();
    refreshCaptures();
  } catch (e) { toast(String(e)); }
}

// ------------------------------------------------------------------ aperçu en grand
function openViewer(i: number) {
  viewing = i;
  let v = document.querySelector<HTMLElement>(".cap-view");
  if (!v) {
    v = document.createElement("div");
    v.className = "cap-view";
    v.tabIndex = -1;
    document.body.append(v);
  }
  const c = caps[i];
  v.innerHTML = `
    <div class="cv-top"><div class="cv-title"><b></b><span>${relTime(c.mtime)} · ${(c.size / 1e6).toFixed(1)} Mo · ${i + 1} / ${caps.length}</span></div>
      <button class="btn" id="cv-copy" style="margin:0">${icon("copy", 16)}<span>Copier</span></button>
      <button class="iconbtn" id="cv-dir" title="Afficher dans l'explorateur">${icon("folder", 18)}</button>
      <button class="iconbtn" id="cv-del" title="Mettre à la corbeille (Suppr)">${icon("trash", 18)}</button>
      <button class="iconbtn" id="cv-close" title="Fermer (Échap)">${icon("close", 18)}</button></div>
    <button class="cv-nav prev" ${i === 0 ? "disabled" : ""}>${icon("back", 22)}</button>
    <img src="${convertFileSrc(c.path)}" alt="">
    <button class="cv-nav next" ${i === caps.length - 1 ? "disabled" : ""}>${icon("chev", 22)}</button>`;
  (v.querySelector(".cv-title b") as HTMLElement).textContent = c.name;
  (v.querySelector("#cv-copy") as HTMLElement).onclick = () => copy(c);
  (v.querySelector("#cv-dir") as HTMLElement).onclick = () => revealItemInDir(c.path);
  (v.querySelector("#cv-del") as HTMLElement).onclick = () => remove(c);
  (v.querySelector("#cv-close") as HTMLElement).onclick = closeViewer;
  (v.querySelector(".prev") as HTMLElement).onclick = () => i > 0 && openViewer(i - 1);
  (v.querySelector(".next") as HTMLElement).onclick = () => i < caps.length - 1 && openViewer(i + 1);
  v.onclick = (e) => { if (e.target === v) closeViewer(); };
  v.focus();
}

function closeViewer() {
  document.querySelector(".cap-view")?.remove();
  viewing = -1;
}

export function initCaptures(t: (t: string) => void) {
  toast = t;
  document.querySelector<HTMLElement>("#cap-shot")!.onclick = () => invoke("take_screenshot");
  document.querySelector<HTMLElement>("#cap-dir")!.onclick = async () => openPath(await invoke<string>("captures_dir"));
  addEventListener("keydown", (e) => {
    if (viewing < 0) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeViewer(); }
    else if (e.key === "ArrowLeft" && viewing > 0) openViewer(viewing - 1);
    else if (e.key === "ArrowRight" && viewing < caps.length - 1) openViewer(viewing + 1);
    else if (e.key === "Delete") remove(caps[viewing]);
    else if (e.key.toLowerCase() === "c" && e.ctrlKey) copy(caps[viewing]);
  }, true);
}
