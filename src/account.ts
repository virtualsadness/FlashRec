// Compte Discord (simple identification) et mises à jour automatiques.
import { invoke } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { icon } from "./icons";
import { menu } from "./library";
import CHANGELOG from "./changelog.json";
import { currentLang } from "./i18n";
import { securityCardHtml, initSecurity } from "./security";
import { notify, unnotify } from "./notify";

type Account = { id: string; username: string; name: string; avatar: string };
let toast: (t: string, ms?: number) => void;
const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

// ------------------------------------------------------------------ compte
function avatarHtml(a: Account, size: number) {
  if (a.avatar) return `<img class="avatar" src="${esc(a.avatar)}" width="${size}" height="${size}" alt="">`;
  return `<span class="avatar ph" style="width:${size}px;height:${size}px">${esc(a.name.slice(0, 1).toUpperCase())}</span>`;
}

async function renderAccount() {
  const box = document.querySelector<HTMLElement>("#account")!;
  const a = await invoke<Account | null>("discord_account");
  const set = document.querySelector<HTMLElement>("#set-account");
  if (a) {
    box.innerHTML = `<button class="acct" title="Connecté avec Discord">${avatarHtml(a, 40)}<span><b>${esc(a.name)}</b><small>@${esc(a.username)}</small></span></button>`;
    (box.querySelector(".acct") as HTMLElement).onclick = (e) => {
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      menu(r.left, r.top - 50, [["close", "Se déconnecter", () => logout(), true]]);
    };
    if (set) {
      set.innerHTML = `<div class="row">${avatarHtml(a, 40)}<div style="flex:1"><b>${esc(a.name)}</b><div class="small">@${esc(a.username)} · connecté avec Discord</div></div>
        <button class="btn" id="btn-logout" style="margin:0">Se déconnecter</button></div>`;
      (set.querySelector("#btn-logout") as HTMLElement).onclick = logout;
    }
  } else {
    box.innerHTML = `<button class="sb-login" title="Identifie-toi avec ton compte Discord">${icon("discord", 18)}<span>Se connecter</span></button>`;
    (box.querySelector("button") as HTMLElement).onclick = login;
    if (set) {
      set.innerHTML = `<div class="row"><div style="flex:1" class="small">Connecte ton compte Discord pour afficher ton pseudo et ton avatar dans FlashRec.
        FlashRec ne voit ni ton mot de passe ni tes messages : uniquement ton profil public.</div>
        <button class="discord" id="btn-login" style="width:auto;padding:0 18px;height:40px">${icon("discord", 18)}<span>Se connecter avec Discord</span></button></div>`;
      (set.querySelector("#btn-login") as HTMLElement).onclick = login;
    }
  }
}

let logging = false;
async function login() {
  if (logging) return;
  logging = true;
  toast("Termine la connexion dans ton navigateur…", 8000);
  try {
    const a = await invoke<Account>("discord_login");
    toast(`Connecté : bienvenue ${a.name} !`);
  } catch (e) {
    toast(String(e), 6000);
  }
  logging = false;
  renderAccount();
}

async function logout() {
  await invoke("discord_logout");
  toast("Déconnecté");
  renderAccount();
}

// ------------------------------------------------------------------ mises à jour
let pending: Update | null = null;
let checking = false;
let announced: string | null = null;
let started = false;

async function checkUpdate(manual: boolean) {
  if (checking) return;
  checking = true;
  const lbl = document.querySelector<HTMLElement>("#upd-state");
  const btn = document.querySelector<HTMLButtonElement>("#btn-upd");
  if (manual) { if (lbl) lbl.textContent = "Recherche en cours…"; btn?.setAttribute("disabled", ""); }
  try {
    pending = await check();
    if (!pending) {
      if (lbl) lbl.innerHTML = `${icon("check", 15)}Tu as la dernière version`;
      if (manual) toast("FlashRec est à jour");
    } else {
      if (lbl) lbl.innerHTML = `<i class="dot paused"></i>Version ${esc(pending.version)} disponible`;
      // trouvée pendant que l'appli tourne : on prévient une fois par version
      if (!manual && announced !== pending.version) {
        if (announced !== null || started) toast("Nouvelle version de FlashRec disponible : clique sur « Nouvelle version » en haut à droite", 8000);
        announced = pending.version;
      }
      showBanner(pending);
      const u = pending;
      notify("update", `Version ${u.version} disponible`, {
        id: `update-${u.version}`, body: "Clique pour voir les nouveautés et mettre à jour",
        action: () => (document.querySelector("#upd-pill") as HTMLElement | null)?.click(),
      });
    }
  } catch {
    if (lbl && manual) lbl.textContent = "Impossible de vérifier pour l'instant (pas de connexion ou serveur indisponible).";
  }
  const last = document.querySelector("#upd-last");
  if (last) last.textContent = `Dernière vérification : ${new Date().toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" })}`;
  btn?.removeAttribute("disabled");
  checking = false;
  renderPending();
}

/** Télécharge, installe et relance. `btn` affiche la progression. */
async function install(u: Update, btn: HTMLElement, show?: (text: string, pct: number) => void) {
  const say = show ?? ((t: string) => { btn.textContent = t; });
  btn.setAttribute("disabled", "");
  let total = 0, got = 0;
  try {
    await u.downloadAndInstall((ev) => {
      if (ev.event === "Started") total = ev.data.contentLength ?? 0;
      if (ev.event === "Progress") {
        got += ev.data.chunkLength;
        const p = total ? Math.round((got / total) * 100) : 0;
        say(total ? `${p} %` : "Téléchargement…", p);
      }
      if (ev.event === "Finished") say("Installation…", 100);
    });
    await relaunch();
  } catch (e) {
    toast(`Mise à jour impossible : ${e}`, 6000);
    btn.removeAttribute("disabled");
    say("Réessayer", 0);
  }
}

/** Bouton « Nouvelle version » en haut à droite + fenêtre avec les nouveautés. */
export function showBanner(u: Update) {
  document.querySelector("#upd-pill")?.remove();
  const pill = document.createElement("button");
  pill.id = "upd-pill";
  pill.innerHTML = `${icon("upcircle", 17)}<span>Nouvelle version</span>`;
  document.querySelector("#quick")!.prepend(pill);
  pill.onclick = (e) => {
    e.stopPropagation();
    const open = document.querySelector("#upd-pop");
    if (open) { closePop(); return; }
    const n = notesOf(u);
    const pop = document.createElement("div");
    pop.id = "upd-pop";
    pop.innerHTML = `<div class="up-head"><div class="up-logo">${icon("bolt", 24)}</div><div><b>FlashRec</b><small>v${esc(u.version)}</small></div></div>
      <ol class="up-notes">${(n.length ? n : ["Améliorations et corrections"]).map((l) => `<li>${esc(l)}</li>`).join("")}</ol>
      <button class="up-go"><i class="up-fill"></i><span>Mise à jour…</span></button>`;
    const r = pill.getBoundingClientRect();
    pop.style.left = `${Math.max(12, r.left)}px`;
    pop.style.top = `${r.bottom + 8}px`;
    document.body.append(pop);
    const go = pop.querySelector<HTMLElement>(".up-go")!;
    go.onclick = () => install(u, go, (t, p) => {
      go.querySelector("span")!.textContent = t;
      (go.querySelector(".up-fill") as HTMLElement).style.width = `${p}%`;
    });
    setTimeout(() => addEventListener("mousedown", outside, true));
  };
}
function outside(e: Event) { if (!(e.target as HTMLElement).closest("#upd-pop, #upd-pill")) closePop(); }
function closePop() {
  const p = document.querySelector<HTMLElement>("#upd-pop");
  removeEventListener("mousedown", outside, true);
  if (!p) return;
  p.classList.add("out");
  setTimeout(() => p.remove(), 160);
}

/** Nouveautés dans la langue de l'appli : « notes_i18n » de latest.json, sinon le texte français. */
function notesOf(u: Update): string[] {
  const t = (u.rawJson?.notes_i18n as Record<string, unknown> | undefined)?.[currentLang()];
  if (Array.isArray(t) && t.length && t.every((l) => typeof l === "string")) return t as string[];
  return notes(u.body);
}

/** Notes de version (texte de la release GitHub) -> lignes sans puces ni titres. */
function notes(body?: string): string[] {
  // les titres (« ## … ») et la ligne « **Installer** » de la page GitHub ne sont pas des nouveautés
  return (body ?? "").split("\n").filter((l) => !/^\s*(#|\*\*)/.test(l))
    .map((l) => l.replace(/^\s*([-*•]|\d+\.)\s*/, "").trim()).filter(Boolean);
}

/** Carte « nouvelle version » sur la page Autres paramètres. */
function renderPending() {
  const box = document.querySelector<HTMLElement>("#upd-new");
  if (!box) return;
  if (!pending) { box.innerHTML = ""; return; }
  const n = notesOf(pending);
  box.innerHTML = `<div class="ab-new">
    <div class="ab-new-head"><div><small>Nouvelle version</small><b>FlashRec ${esc(pending.version)}</b></div>
      <button class="btn primary" id="btn-install" style="margin:0">${icon("export", 16)}<span>Installer et relancer</span></button></div>
    ${n.length ? `<ul>${n.map((l) => `<li>${esc(l)}</li>`).join("")}</ul>` : `<div class="small">Améliorations et corrections</div>`}
  </div>`;
  const b = box.querySelector<HTMLElement>("#btn-install")!;
  b.onclick = () => install(pending!, b);
}

// ------------------------------------------------------------------ pages
export function settingsCardsHtml() {
  return `
      <div class="card">
        <h2>Compte</h2><div class="sep"></div>
        <div id="set-account"></div>
      </div>`;
}

export function aboutPageHtml() {
  const fmt = (d: string) => new Date(d + "T12:00:00").toLocaleDateString("fr-FR", { day: "numeric", month: "long", year: "numeric" });
  return `
    <div class="page" id="page-about">
      <div class="kicker">Autres paramètres</div>
      <h1>À propos de FlashRec</h1>
      <div class="sub">Version, mises à jour et nouveautés</div>
      <div class="ab-hero">
        <div class="ab-logo">${icon("bolt", 34)}</div>
        <div class="ab-id"><b>FlashRec</b><span>Version <span id="app-ver"></span></span><small id="upd-state"></small></div>
        <span class="grow"></span>
        <div class="ab-act"><button class="btn primary" id="btn-upd" style="margin:0">${icon("reset", 16)}<span>Rechercher une mise à jour</span></button>
          <small id="upd-last"></small></div>
      </div>
      <div id="upd-new"></div>
      ${securityCardHtml()}
      <div class="kicker" style="margin-top:26px">Nouveautés</div>
      <div class="ab-log">
        ${CHANGELOG.map((r, i) => `
          <div class="ab-rel${i === 0 ? " cur" : ""}">
            <div class="ab-rel-head"><b>${esc(r.version)}</b>${i === 0 ? `<span class="ab-tag">Version actuelle</span>` : ""}<span class="ab-date">${esc(fmt(r.date))}</span></div>
            ${r.title ? `<div class="ab-rel-title">${esc(r.title)}</div>` : ""}
            <ul>${r.items.map((it) => `<li>${esc(it)}</li>`).join("")}</ul>
          </div>`).join("")}
      </div>
    </div>`;
}

export async function initAccount(t: (t: string, ms?: number) => void) {
  toast = t;
  renderAccount();
  const v = document.querySelector("#app-ver");
  const ver = await invoke<string>("app_version");
  if (v) v.textContent = ver;
  // juste après une mise à jour : on le dit, et l'annonce de cette version n'a plus lieu d'être
  const last = localStorage.getItem("flashrec.version");
  if (last && last !== ver) {
    const r = CHANGELOG.find((c) => c.version === ver);
    notify("info", `FlashRec mis à jour en version ${ver}`, { id: `updated-${ver}`, body: r?.title, action: () => document.querySelector<HTMLElement>('.nav[data-page="about"]')?.click() });
  }
  localStorage.setItem("flashrec.version", ver);
  unnotify(`update-${ver}`);
  initSecurity();
  const b = document.querySelector<HTMLElement>("#btn-upd");
  if (b) b.onclick = () => checkUpdate(true);
  setTimeout(() => checkUpdate(false).then(() => { started = true; }), 4000);
  setInterval(() => checkUpdate(false), 20 * 60_000); // toutes les 20 min : le bouton et la notification arrivent sans relancer
}
