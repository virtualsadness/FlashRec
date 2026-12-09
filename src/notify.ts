// Cloche des notifications (en haut à droite) : mises à jour, clips, problèmes d'enregistrement…
// Gardées entre deux lancements. Les textes sont en français : la traduction de l'interface s'en charge.
import { icon } from "./icons";

export type Kind = "update" | "clip" | "error" | "info";
type Note = { id: string; kind: Kind; title: string; body?: string; time: number; read: boolean };

const KEY = "flashrec.notifications";
const MAX = 40;
const ICON: Record<Kind, string> = { update: "upcircle", clip: "film", error: "bug", info: "bolt" };
const actions = new Map<string, () => void>();
let list: Note[] = load();

function load(): Note[] {
  try { return JSON.parse(localStorage.getItem(KEY) ?? "[]"); } catch { return []; }
}
function save() { localStorage.setItem(KEY, JSON.stringify(list.slice(0, MAX))); }
const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]!));

/**
 * Ajoute une notification. `id` évite les doublons (la même mise à jour n'est annoncée qu'une fois).
 * `quiet` : rangée dans la liste sans allumer la pastille (ex. clip sauvegardé, déjà signalé à l'écran).
 * `action` : ce que fait un clic sur la notification (gardé tant que l'appli tourne).
 */
export function notify(kind: Kind, title: string, opts: { id?: string; body?: string; quiet?: boolean; action?: () => void } = {}) {
  const id = opts.id ?? `${kind}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  if (opts.action) actions.set(id, opts.action);
  const old = list.find((n) => n.id === id);
  if (old) { if (opts.action) render(); return; }
  list.unshift({ id, kind, title, body: opts.body, time: Date.now(), read: !!opts.quiet });
  list = list.slice(0, MAX);
  save();
  render();
  if (!opts.quiet) document.querySelector("#q-bell")?.classList.add("ring");
  setTimeout(() => document.querySelector("#q-bell")?.classList.remove("ring"), 1200);
}

/** Retire une notification (ex. la mise à jour une fois installée). */
export function unnotify(id: string) {
  list = list.filter((n) => n.id !== id);
  save();
  render();
}

function when(t: number): string {
  const d = new Date(t), now = new Date();
  const min = Math.floor((now.getTime() - t) / 60000);
  const hm = d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
  if (min < 1) return "à l'instant";
  if (min < 60) return `il y a ${min} min`;
  if (d.toDateString() === now.toDateString()) return `aujourd'hui ${hm}`;
  const y = new Date(now); y.setDate(now.getDate() - 1);
  if (d.toDateString() === y.toDateString()) return `hier ${hm}`;
  return d.toLocaleDateString("fr-FR", { day: "numeric", month: "long", year: "numeric" });
}

/** Pastille (nombre de non lues) et contenu de la fenêtre si elle est ouverte. */
function render() {
  const bell = document.querySelector<HTMLElement>("#q-bell");
  if (bell) {
    const n = list.filter((x) => !x.read).length;
    let dot = bell.querySelector<HTMLElement>(".bell-dot");
    if (!dot) { dot = document.createElement("i"); dot.className = "bell-dot"; bell.append(dot); }
    dot.textContent = n > 9 ? "9+" : String(n);
    dot.style.display = n ? "" : "none";
  }
  const box = document.querySelector<HTMLElement>("#nt-list");
  if (!box) return;
  if (!list.length) {
    box.innerHTML = `<div class="nt-empty">${icon("bell", 26)}<span>Aucune notification</span></div>`;
    return;
  }
  // une mise à jour disponible reste en tête
  const shown = [...list.filter((n) => n.kind === "update"), ...list.filter((n) => n.kind !== "update")];
  box.innerHTML = shown.map((n) => `
    <div class="nt-item k-${n.kind}${n.read ? "" : " unread"}${actions.has(n.id) ? " act" : ""}" data-id="${esc(n.id)}">
      <div class="nt-ico">${icon(ICON[n.kind], 17)}</div>
      <div class="nt-txt"><b>${esc(n.title)}</b>${n.body ? `<span>${esc(n.body)}</span>` : ""}<small>${when(n.time)}</small></div>
      <button class="nt-x" title="Retirer">${icon("close", 14)}</button>
    </div>`).join("");
  box.querySelectorAll<HTMLElement>(".nt-item").forEach((el) => {
    const id = el.dataset.id!;
    el.querySelector<HTMLElement>(".nt-x")!.onclick = (e) => { e.stopPropagation(); unnotify(id); };
    el.onclick = () => { const a = actions.get(id); if (a) { closePanel(); a(); } };
  });
}

function outside(e: Event) {
  if (!(e.target as HTMLElement).closest("#nt-pop, #q-bell")) closePanel();
}
function closePanel() {
  const p = document.querySelector<HTMLElement>("#nt-pop");
  removeEventListener("mousedown", outside, true);
  if (!p) return;
  p.classList.add("out");
  setTimeout(() => p.remove(), 160);
}

/** Ouvre / ferme la fenêtre des notifications sous la cloche ; tout passe en « lu ». */
export function toggleBell(b: HTMLElement) {
  if (document.querySelector("#nt-pop")) { closePanel(); return; }
  document.querySelector<HTMLElement>("#upd-pop")?.remove();
  const pop = document.createElement("div");
  pop.id = "nt-pop";
  pop.innerHTML = `<div class="nt-head"><b>Notifications</b><button class="nt-clear">Tout effacer</button></div><div id="nt-list"></div>`;
  const r = b.getBoundingClientRect();
  pop.style.right = `${Math.max(12, innerWidth - r.right - 8)}px`;
  pop.style.top = `${r.bottom + 8}px`;
  document.body.append(pop);
  pop.querySelector<HTMLElement>(".nt-clear")!.onclick = () => { list = []; save(); render(); };
  render();
  list.forEach((n) => (n.read = true));
  save();
  // la pastille s'éteint, les non lues restent marquées dans la liste tant qu'elle est ouverte
  const dot = b.querySelector<HTMLElement>(".bell-dot");
  if (dot) dot.style.display = "none";
  setTimeout(() => addEventListener("mousedown", outside, true));
}

/** À appeler une fois la cloche créée. */
export function initBell() {
  render();
  // les heures (« il y a 3 min ») avancent
  setInterval(() => { if (document.querySelector("#nt-pop")) render(); }, 60_000);
}
