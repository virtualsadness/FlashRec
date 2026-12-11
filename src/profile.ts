// Carte de profil façon Discord, ouverte en cliquant sur son pseudo en bas à gauche :
// bannière, avatar (+ décoration), badges, date d'arrivée sur Discord, et l'activité « Joue à FlashRec »
// telle qu'elle s'affiche sur Discord, avec un statut perso qu'on écrit ici.
// Discord ne donne pas aux applis le statut en ligne/absent ni le statut personnalisé de Discord :
// on montre donc uniquement ce que FlashRec affiche lui-même.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { icon } from "./icons";

export type Account = {
  id: string; username: string; name: string; avatar: string;
  banner?: string; accent?: number | null; flags?: number; nitro?: number; decoration?: string; full?: boolean;
};

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

// badges publics de Discord : bit → [nom, image du CDN de Discord]
const BADGES: [number, string, string][] = [
  [0, "Équipe Discord", "5e74e9b61934fc1f67c65515d1f7e60d"],
  [1, "Propriétaire d'un serveur partenaire", "3f9748e53446a137a052f3454e2de41e"],
  [2, "Événements HypeSquad", "bf01d1073931f921909045f3a39fd264"],
  [3, "Chasseur de bugs", "2717692c7dca7289b35297368a940dd0"],
  [14, "Chasseur de bugs doré", "848f79194d4be5ff5f81505cbd0ce1e6"],
  [6, "HypeSquad Bravery", "8a88d63823d8a71cd5e390baa45efa02"],
  [7, "HypeSquad Brilliance", "011940fd013da3f7fb926e4a1cd2e618"],
  [8, "HypeSquad Balance", "3aa41de486fa12454c3761e8e223442e"],
  [9, "Soutien de la première heure", "7060786766c9c840eb3019e725d2b358"],
  [17, "Développeur de bot vérifié", "6df5892e0f35b051f8b61eace34f4967"],
  [18, "Ancien modérateur", "fee1624003e2fee35cb398e125dc479b"],
  [22, "Développeur actif", "6bdc42827a38498929a4920da12695d9"],
];
const NITRO = "2ba85e8026a8614b640c2837bcdfe21b";
const badgeImg = (hash: string, title: string) =>
  `<img class="pf-badge" src="https://cdn.discordapp.com/badge-icons/${hash}.png" alt="" title="${esc(title)}" onerror="this.remove()">`;

function joined(id: string): string {
  try {
    const ms = Number((BigInt(id) >> 22n) + 1420070400000n);
    return new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  } catch {
    return "";
  }
}

const hex = (n: number) => "#" + n.toString(16).padStart(6, "0");
const STATE: Record<string, string> = { rec: "Enregistre en continu", paused: "En pause" };

let unlisten: UnlistenFn | null = null;
let tick = 0;
let flush: (() => void) | null = null;

export function closeProfile() {
  flush?.();
  flush = null;
  clearInterval(tick);
  unlisten?.();
  unlisten = null;
  document.querySelector("#pf-pop")?.remove();
  document.removeEventListener("mousedown", outside, true);
  document.removeEventListener("keydown", onKey);
}
function outside(e: Event) {
  if (!(e.target as HTMLElement).closest("#pf-pop, .acct")) closeProfile();
}
function onKey(e: KeyboardEvent) {
  if (e.key === "Escape") closeProfile();
}

export async function openProfile(a: Account, anchor: DOMRect, act: { logout: () => void; refresh: () => void }) {
  if (document.querySelector("#pf-pop")) return closeProfile();
  const cfg = await invoke<Record<string, unknown>>("get_config");
  const status = String(cfg.discord_status ?? "");
  const on = cfg.discord_presence !== false;
  const avatar = a.avatar ? a.avatar.replace("size=128", "size=256") : "";
  const bannerStyle = a.banner
    ? `background-image:url('${esc(a.banner)}')`
    : `background:${a.accent != null ? hex(a.accent) : "#5865f2"}`;
  const flags = a.flags ?? 0;
  const badges = BADGES.filter(([bit]) => flags & (1 << bit)).map(([, n, h]) => badgeImg(h, n)).join("") + ((a.nitro ?? 0) > 0 ? badgeImg(NITRO, "Nitro") : "");

  const pop = document.createElement("div");
  pop.id = "pf-pop";
  pop.innerHTML = `
    <div class="pf-banner" style="${bannerStyle}"></div>
    <div class="pf-av">
      ${avatar ? `<img src="${esc(avatar)}" alt="">` : `<span class="pf-ph">${esc(a.name.slice(0, 1).toUpperCase())}</span>`}
      ${a.decoration ? `<img class="pf-deco" src="${esc(a.decoration)}" alt="" onerror="this.remove()">` : ""}
    </div>
    ${badges ? `<div class="pf-badges">${badges}</div>` : ""}
    <div class="pf-body">
      <div class="pf-name">${esc(a.name)}</div>
      <div class="pf-user">${esc(a.username)}</div>
      ${a.full ? "" : `<div class="pf-hint">${icon("reset", 14)}<span>Actualise ton profil pour voir ta bannière et tes badges.</span></div>`}
      <div class="pf-sec">
        <div class="pf-h">Activité</div>
        <div class="pf-act">
          <div class="pf-app">${icon("bolt", 30)}</div>
          <div class="pf-act-txt">
            <b>FlashRec</b>
            <span id="pf-details">…</span>
            <span id="pf-state"></span>
            <span class="pf-time" id="pf-time"></span>
          </div>
        </div>
        <div class="pf-live" id="pf-live"></div>
      </div>
      <div class="pf-sec">
        <div class="pf-h">Statut perso sur Discord</div>
        <input id="pf-status" maxlength="100" placeholder="Ex. : En patrouille 🚓" value="${esc(status)}">
        <div class="pf-small">S'affiche sous « FlashRec » sur ton profil Discord. Vide = durée du replay.</div>
      </div>
      <div class="pf-sec">
        <div class="pf-h">Membre Discord depuis</div>
        <div class="pf-since">${icon("discord", 15)}<span>${esc(joined(a.id))}</span></div>
      </div>
      <div class="pf-foot">
        <button class="btn" id="pf-refresh">${icon("reset", 15)}<span>Actualiser</span></button>
        <button class="btn" id="pf-logout">${icon("close", 15)}<span>Se déconnecter</span></button>
      </div>
    </div>`;
  document.body.appendChild(pop);

  // placée au-dessus du pseudo, sans sortir de la fenêtre
  const h = pop.offsetHeight;
  pop.style.left = `${Math.max(8, Math.min(anchor.left, innerWidth - pop.offsetWidth - 8))}px`;
  pop.style.top = `${Math.max(8, anchor.top - h - 10)}px`;

  const $ = (s: string) => pop.querySelector<HTMLElement>(s)!;
  let started = 0, connected = false, recState = "";
  const replay = () => `Replay de ${Number(cfg.save_seconds) || 60} s`;
  const draw = () => {
    $("#pf-details").textContent = STATE[recState] ?? "Ouvert";
    const s = ($("#pf-status") as HTMLInputElement).value.trim();
    $("#pf-state").textContent = s || replay();
    if (started) {
      const t = Math.max(0, Math.floor(Date.now() / 1000 - started));
      const hh = Math.floor(t / 3600), mm = Math.floor((t % 3600) / 60), ss = t % 60;
      $("#pf-time").textContent = `${hh ? hh + ":" : ""}${String(mm).padStart(hh ? 2 : 1, "0")}:${String(ss).padStart(2, "0")} écoulées`;
    }
    const live = $("#pf-live");
    live.className = "pf-live " + (!on ? "off" : connected ? "ok" : "wait");
    live.innerHTML = !on
      ? `<i></i><span>Désactivé dans Réglages → Comportement</span>`
      : connected
        ? `<i></i><span>Visible sur ton profil Discord</span>`
        : `<i></i><span>Ouvre Discord sur ce PC pour l'afficher</span>`;
  };
  const poll = async () => {
    const p = await invoke<{ started: number; connected: boolean }>("presence_info").catch(() => null);
    if (p) ({ started, connected } = p);
    draw();
  };
  recState = (await invoke<{ state: string }>("rec_status").catch(() => ({ state: "" }))).state;
  await poll();
  let n = 0;
  tick = window.setInterval(() => (++n % 5 === 0 ? poll() : draw()), 1000);
  unlisten = await listen<{ state: string }>("rec-status", (e) => { recState = e.payload.state; draw(); });

  const input = $("#pf-status") as HTMLInputElement;
  let saved = status;
  const save = async () => {
    const v = input.value.trim();
    if (v === saved) return;
    saved = v;
    await invoke("set_config", { key: "discord_status", value: v });
    draw();
  };
  flush = () => void save();
  input.oninput = draw;
  input.onblur = save;
  input.onkeydown = (e) => { if (e.key === "Enter") { save(); input.blur(); } };
  $("#pf-refresh").onclick = () => { closeProfile(); act.refresh(); };
  $("#pf-logout").onclick = () => { closeProfile(); act.logout(); };

  setTimeout(() => {
    document.addEventListener("mousedown", outside, true);
    document.addEventListener("keydown", onKey);
  });
}
