import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import { icon } from "./icons";
import { Particles } from "./particles";
import THEMES from "./themes.json";
import { open as pickDir } from "@tauri-apps/plugin-dialog";
import { menu } from "./library";
import { clipsPageHtml, initLibrary, refreshAll, refreshExports, openFolder, markGroups, currentGroup } from "./library";
import { initEditor, openEditor, closeEditor, editorOpen, dialog, isChannelLink } from "./editor";
import { initAccount, settingsCardsHtml, aboutPageHtml } from "./account";
import { capturesPageHtml, initCaptures, refreshCaptures } from "./captures";
import { watchPageHtml, initViewer, openViewer, stopViewer } from "./viewer";
import { persoPageHtml, initPerso, isVideo, bgUrl, bgName, validBg } from "./personalize";
import { setLang, currentLang, LANGS } from "./i18n";
import { notify, toggleBell, initBell } from "./notify";

type Cfg = Record<string, any>;
type Theme = Record<string, string>;
const win = getCurrentWindow();
const $ = <T extends HTMLElement = HTMLElement>(s: string) => document.querySelector(s) as T;
let cfg: Cfg = {};
const DURATIONS = [30, 60, 120, 180, 300];
const durShort = (s: number) => (s < 60 ? `${s} s` : `${s / 60} min`);
const durLong = (s: number) => (s < 60 ? `${s} secondes` : s === 60 ? "1 minute" : `${s / 60} minutes`);

async function setCfg(key: string, value: unknown) {
  cfg[key] = value;
  await invoke("set_config", { key, value });
}

// ------------------------------------------------------------------ thème
const fx = new Particles($<HTMLCanvasElement>("#fx"));

const LIGHT = {
  BG: "#eceef3", SIDEBAR: "rgba(255, 255, 255, 0.82)", SURFACE: "#ffffff", SURFACE2: "#f3f4f8", SURFACE3: "#e6e8ee",
  BORDER: "#dde0e7", BORDER2: "#c9cdd7", TEXT: "#15161c", MUTED: "#646a78", CARD: "rgba(255, 255, 255, 0.86)", OFF: "#cdd1da",
};

function applyTheme(name: string) {
  const t = { ...((THEMES as Record<string, Theme>)[name] ?? (THEMES as Record<string, Theme>).rouge) };
  document.body.dataset.theme = name;
  const light = cfg.mode === "light";
  if (light) {
    Object.assign(t, LIGHT);
    if (name === "glace") Object.assign(t, { ACCENT: "#3d4656", ACCENT2: "#5c6678" });
    t.ACCENT_DIM = `color-mix(in srgb, ${t.ACCENT} 18%, white)`;
  }
  document.body.classList.toggle("light", light);
  const r = document.documentElement.style;
  const map: Record<string, string> = {
    "--bg": t.BG, "--sidebar": t.SIDEBAR, "--surface": t.SURFACE, "--surface2": t.SURFACE2, "--surface3": t.SURFACE3,
    "--border": t.BORDER, "--border2": t.BORDER2, "--text": t.TEXT, "--muted": t.MUTED, "--accent": t.ACCENT,
    "--accent2": t.ACCENT2, "--accent-dim": t.ACCENT_DIM, "--card": t.CARD, "--off": t.OFF,
  };
  for (const [k, v] of Object.entries(map)) r.setProperty(k, v);
  fx.setTheme(t.FX, t.BG, t.ACCENT, t.ACCENT2);
  applyBackground();   // le voile dépend du mode
  updateModeBtn();
  document.querySelectorAll<HTMLElement>(".seg button[data-mode]").forEach((x) => x.classList.toggle("on", x.dataset.mode === (cfg.mode ?? "dark")));
}

// ------------------------------------------------------------------ fond d'écran (image ou vidéo)
function applyBackground() {
  const v = (cfg.bg_image as string) || "";
  const on = !!v;
  document.body.classList.toggle("has-bg", on);
  const bg = $("#bg"), vid = $<HTMLVideoElement>("#bg-video");
  const video = on && isVideo(v);
  const url = on ? bgUrl(v) : "";
  bg.style.backgroundImage = on && !video ? `url("${url}")` : "";
  if (video) {
    if (vid.dataset.src !== url) { vid.dataset.src = url; vid.src = url; }
    vid.style.display = "block";
    if (document.hasFocus()) vid.play().catch(() => {});
  } else {
    vid.pause(); vid.removeAttribute("src"); vid.dataset.src = ""; vid.load(); vid.style.display = "none";
  }
  const blur = Number(cfg.bg_blur ?? 4);
  // flou à 0 : le fond reste net partout, menus et panneaux compris (transparents, sans verre)
  document.body.classList.toggle("clear-glass", on && blur === 0);
  bg.style.filter = blur ? `blur(${blur}px)` : "";
  bg.style.inset = `${-blur * 2}px`;
  const d = Number(cfg.bg_dim ?? 55) / 100;
  // en clair, le voile blanc part de 35 % : un fond sombre resterait sinon gris et peu lisible
  $("#bg-dim").style.opacity = String(cfg.mode === "light" ? 0.35 + d * 0.65 : d);
  fx.transparent = on;
  fx.draw();
  const name = document.querySelector("#bg-name");
  if (name) name.textContent = bgName(v);
}

// ------------------------------------------------------------------ barre du haut : accès rapides
function updateModeBtn() {
  const b = document.querySelector<HTMLElement>("#q-mode");
  if (!b) return;
  const light = cfg.mode === "light";
  b.innerHTML = icon(light ? "sun" : "moon", 18);
  b.dataset.tip = light ? "Thème : clair" : "Thème : sombre";
}

function setMode(m: string) {
  const f = (window as any).__flashrecSetMode;
  if (f) return f(m);
  setCfg("mode", m).then(() => applyTheme(cfg.theme));
}

function buildQuick() {
  const q = $("#quick");
  const items: [string, string, string, (b: HTMLElement) => void][] = [
    ["q-perso", "shirt", "Personnalisation", () => go("perso")],
    ["q-mode", "moon", "Thème", () => setMode(cfg.mode === "light" ? "dark" : "light")],
    ["q-lang", "translate", "Langue", (b) => {
      const r = b.getBoundingClientRect();
      menu(r.left - 60, r.bottom + 6, LANGS.map(([k, name]) =>
        [k === currentLang() ? "check" : "", name, () => { setLang(k); setCfg("lang", k); }] as [string, string, () => void]));
      document.querySelector(".ctx")?.classList.add("lang-menu");
    }],
    ["q-color", "palette", "Couleurs", (b) => {
      const r = b.getBoundingClientRect();
      menu(r.left - 150, r.bottom + 6, Object.entries(THEMES as Record<string, Theme>).map(([k, t]) =>
        [k === cfg.theme ? "check" : "palette", t.name, () => {
          applyTheme(k); setCfg("theme", k);
          const s = document.querySelector<HTMLSelectElement>("#theme"); if (s) s.value = k;
          document.querySelectorAll<HTMLElement>(".swatch").forEach((x) => x.classList.toggle("on", x.title === t.name));
        }] as [string, string, () => void]));
    }],
    ["q-bell", "bell", "Notifications", (b) => toggleBell(b)],
    ["q-set", "settings", "Réglages", () => go("settings")],
  ];
  for (const [id, ic, tip, fn] of items) {
    const b = document.createElement("button");
    b.className = "qbtn";
    b.id = id;
    b.dataset.tip = tip;
    b.innerHTML = icon(ic, 18);
    b.onclick = () => fn(b);
    q.append(b);
  }
  updateModeBtn();
  initBell();
  loadKeyLabels();
  // F11 : plein écran (et Échap pour en sortir)
  window.addEventListener("keydown", async (e) => {
    if (document.body.classList.contains("ed-full")) return;   // l'éditeur gère son propre plein écran
    const w = getCurrentWindow();
    if (e.key === "F11") { e.preventDefault(); await w.setFullscreen(!(await w.isFullscreen())).catch(() => {}); }
    else if (e.key === "Escape" && (await w.isFullscreen().catch(() => false))) await w.setFullscreen(false).catch(() => {});
  });
}

// ------------------------------------------------------------------ petits messages
let toastTimer = 0;
export function toast(text: string, ms = 3500) {
  const el = $("#toast");
  el.textContent = text;
  el.classList.add("on");
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => el.classList.remove("on"), ms);
}

// ------------------------------------------------------------------ navigation
const PAGES = [
  { id: "clips", label: "Mes clips", icon: "clips", group: "Bibliothèque" },
  { id: "exports", label: "Exports", icon: "export", group: "Bibliothèque" },
  { id: "captures", label: "Captures d'écran", icon: "camera", group: "Bibliothèque" },
  { id: "perso", label: "Personnaliser", icon: "shirt", group: "Application" },
  { id: "about", label: "Autres paramètres", icon: "settings", group: "Application" },
];

function buildNav() {
  const nav = $("#nav");
  let group = "";
  for (const p of PAGES) {
    if (p.group !== group) {
      if (group === "Bibliothèque") {
        // groupes créés par l'utilisateur, entre Bibliothèque et Application
        const g = document.createElement("div");
        g.innerHTML = `<div class="sb-label sb-groups"><span>Groupes</span><button id="grp-add" title="Nouveau groupe">${icon("plus", 14)}</button></div><div id="nav-groups"></div>`;
        nav.append(...g.childNodes);
      }
      group = p.group;
      const l = document.createElement("div");
      l.className = "sb-label";
      l.textContent = group;
      nav.append(l);
    }
    const b = document.createElement("button");
    b.className = "nav";
    b.dataset.page = p.id;
    b.dataset.tip = p.label;
    b.innerHTML = `${icon(p.icon, 19)}<span>${p.label}</span>`;
    b.onclick = () => {
      if (p.id === "clips" && currentGroup()) openFolder(null);
      go(p.id);
    };
    nav.append(b);
  }
  // haut du menu : accueil, état de l'enregistrement, dossier des clips
  $("#sb-home").innerHTML = `${icon("home", 15)}<span>Accueil</span>`;
  $("#sb-home").onclick = () => { if (currentGroup()) openFolder(null); go("clips"); };
  $(".bolt").innerHTML = icon("bolt", 20);
  // menu replié (icônes seules)
  const col = $("#sb-collapse");
  const applyCollapse = () => {
    // fenêtre étroite (portable) : menu replié tout seul pour laisser la place au contenu
    document.body.classList.toggle("sb-mini", !!cfg.sidebar_mini || window.innerWidth < 1180);
    col.innerHTML = icon("panel", 17);
    col.title = cfg.sidebar_mini ? "Déplier le menu" : "Replier le menu";
  };
  col.onclick = () => { setCfg("sidebar_mini", !cfg.sidebar_mini); applyCollapse(); };
  applyCollapse();
  window.addEventListener("resize", applyCollapse);
}


let perso: { refresh: () => void } | null = null;

// ------------------------------------------------------------------ onglets (comme un navigateur)
const TAB_INFO: Record<string, [string, string]> = {
  clips: ["Mes clips", "clips"], exports: ["Exports", "export"], captures: ["Captures d'écran", "camera"],
  perso: ["Personnaliser", "shirt"], about: ["Autres paramètres", "settings"], settings: ["Réglages", "settings"],
  editor: ["Montage", "film"], watch: ["Lecture", "play"],
};
let tabs: string[] = [];
let current = "";
let justOpened = "";

function renderTabs() {
  const box = $("#tabs");
  box.replaceChildren(...tabs.map((id) => {
    const [name, ic] = TAB_INFO[id] ?? [id, "clips"];
    const label = (id === "clips" && currentGroup()) || name;
    const t = document.createElement("div");
    t.className = "tab-btn" + (id === current ? " on" : "") + (id === justOpened ? " enter" : "");
    t.dataset.tab = id;
    t.title = label;
    t.innerHTML = `${icon(ic, 14)}<span></span><button class="tab-x" title="Fermer l'onglet">${icon("close", 11)}</button>`;
    (t.querySelector("span") as HTMLElement).textContent = label;
    t.onmousedown = (e) => { if (e.button === 1) { e.preventDefault(); closeTab(id); } };   // clic molette = fermer
    t.onclick = (e) => { if (!(e.target as HTMLElement).closest(".tab-x")) go(id); };
    (t.querySelector(".tab-x") as HTMLElement).onclick = () => closeTab(id);
    return t;
  }));
  justOpened = "";
}

async function closeTab(id: string) {
  if (id === "editor" && editorOpen() && !(await closeEditor())) return;
  if (id === "watch") stopViewer();   // fermer l'onglet Lecture coupe la vidéo et le son
  // petite animation de fermeture avant de retirer l'onglet
  const el = document.querySelector<HTMLElement>(`.tab-btn[data-tab="${id}"]`);
  if (el) { el.style.width = `${el.offsetWidth}px`; el.classList.add("leaving"); await new Promise((r) => setTimeout(r, 190)); }
  const i = tabs.indexOf(id);
  tabs = tabs.filter((t) => t !== id);
  if (id === current || !tabs.length) {
    const next = tabs[Math.min(i, tabs.length - 1)] ?? "clips";
    current = "";
    await go(next);
  } else renderTabs();
}

async function go(id: string) {
  if (id === "perso") perso?.refresh();
  if (id === "exports") refreshExports();
  if (id === "captures") refreshCaptures();
  if (id !== "editor" && editorOpen() && !(await closeEditor())) return;
  if (id !== "watch" && current === "watch") stopViewer();
  if (!editorOpen()) tabs = tabs.filter((t) => t !== "editor" || id === "editor");
  if (!tabs.includes(id)) {
    // nouvel onglet juste après l'onglet actif
    const at = tabs.indexOf(current);
    tabs.splice(at < 0 ? tabs.length : at + 1, 0, id);
    justOpened = id;
  }
  const changed = current !== id;
  current = id;
  renderTabs();
  document.querySelectorAll<HTMLElement>(".nav").forEach((b) => b.classList.toggle("on", b.dataset.page === id));
  document.querySelectorAll<HTMLElement>(".page").forEach((p) => {
    const on = p.id === "page-" + id;
    p.classList.toggle("on", on);
    if (on && changed) { p.classList.remove("page-in"); void p.offsetWidth; p.classList.add("page-in"); }   // rejoue l'entrée
  });
  markGroups();
}

// ------------------------------------------------------------------ effet de clic (onde)
const RIPPLE = ".tab-btn, #sidebar .nav, .btn, .seg button, .sb-home, .sb-banner, .chip, .preset, .discord, .opt";
document.addEventListener("pointerdown", (e) => {
  const host = (e.target as HTMLElement).closest<HTMLElement>(RIPPLE);
  if (!host || (e.target as HTMLElement).closest(".tab-x") || host.hasAttribute("disabled")) return;
  const r = host.getBoundingClientRect();
  const size = Math.max(r.width, r.height) * 2.2;
  const w = document.createElement("span");
  w.className = "ripple";
  w.style.width = w.style.height = `${size}px`;
  w.style.left = `${e.clientX - r.left - size / 2}px`;
  w.style.top = `${e.clientY - r.top - size / 2}px`;
  host.classList.add("rip-host");
  host.append(w);
  setTimeout(() => w.remove(), 650);
});

// ------------------------------------------------------------------ pages
function buildPages() {
  $("#pages").innerHTML = clipsPageHtml() + watchPageHtml() + capturesPageHtml() + persoPageHtml() + aboutPageHtml() + `<div class="page" id="page-editor"></div>
    <div class="page" id="page-settings">
      <h1>Réglages</h1>
      <div class="sub">Tout est appliqué immédiatement</div>
      <div class="card" id="pc-card">
        <h2>Ton PC</h2><div class="sep"></div>
        <div id="pc-body"><div class="small">Analyse de ton PC…</div></div>
      </div>
      ${settingsCardsHtml()}
      <div class="card">
        <h2>Enregistrement</h2><div class="sep"></div>
        <div class="row"><label>Qualité d'image</label><select id="quality">
          <option value="balanced">Équilibrée (fichiers légers)</option><option value="high">Haute</option>
          <option value="ultra">Ultra (fichiers lourds)</option></select></div>
        <div class="row"><label>Fluidité</label><select id="fps">
          <option value="30">30 images/s</option><option value="60">60 images/s</option>
          <option value="120">120 images/s</option><option value="144">144 images/s</option></select></div>
        <div class="row"><label>Ce qui est filmé</label><select id="source"
          title="Tout un écran, ou une seule application (le reste de l'écran n'est pas filmé). Si l'appli est fermée, FlashRec filme l'écran en attendant et bascule dès qu'elle s'ouvre."></select></div>
        <div class="row"><label>Micro</label><label class="switch"><input type="checkbox" data-cfg="record_mic"><span class="track"></span>
          <span>Enregistrer mon micro (piste séparée, supprimable au montage)</span></label></div>
      </div>
      <div class="card">
        <h2>Raccourcis</h2><div class="sep"></div>
        <div class="row"><label>Sauvegarder un clip</label><button class="keycap" data-key="hotkey"></button>
          <span class="small">Clique, puis appuie sur la touche voulue</span></div>
        <div class="row"><label>Capture d'écran</label><button class="keycap" data-key="screenshot_hotkey"></button>
          <span class="small">Image de ce qui est filmé, copiée tout de suite (Ctrl+V dans Discord)</span></div>
      </div>
      <div class="card">
        <h2>Envoi</h2><div class="sep"></div>
        <div class="row"><label>Limite Discord</label>
          <div class="stepper"><button id="lim-m">−</button><input id="limit" type="number" min="1" max="10000"><span>Mo</span><button id="lim-p">+</button></div>
          <div class="presets" id="lim-presets">
            <button class="preset" data-mb="10">10 Mo · sans Nitro</button><button class="preset" data-mb="50">50 Mo · Nitro Basic</button>
            <button class="preset" data-mb="500">500 Mo · Nitro</button></div></div>
        <div class="row"><label>Dossier des clips</label><input type="text" id="clipsdir" readonly>
          <button class="btn" id="btn-browse" style="margin:0">Changer…</button></div>
        <div class="row"><label>Salon Discord</label><input type="text" id="webhook" spellcheck="false" placeholder="Lien du salon : https://discord.com/channels/…">
          <button class="btn" id="btn-wtest" style="margin:0">${icon("send", 16)}<span>Tester</span></button></div>
        <div class="small" style="margin:-4px 0 6px 164px">Dans Discord : clic droit sur le salon de ton staff → Copier le lien. Ensuite, « Partager sur Discord » copie le clip et t'ouvre ce salon : tu n'as plus qu'à faire Ctrl+V puis Entrée.</div>
      </div>
      <div class="card">
        <h2>Apparence</h2><div class="sep"></div>
        <div class="row"><label>Couleurs</label><select id="theme"></select></div>
        <div class="row"><label>Mode</label><div class="seg" id="set-mode"><button data-mode="dark">${icon("moon", 15)}Sombre</button><button data-mode="light">${icon("sun", 15)}Clair</button></div></div>
        <div class="row"><label>Fond d'écran</label><span id="bg-name" style="flex:0 1 auto"></span>
          <button class="btn" id="go-perso" style="margin:0">${icon("shirt", 16)}<span>Changer de fond…</span></button></div>
        <div class="row"><label>Effet</label>
          <label class="switch"><input type="checkbox" id="particles"><span class="track"></span>
          <span>Particules animées quand aucun fond d'écran n'est choisi</span></label></div>
      </div>
      <div class="card">
        <h2>Comportement</h2><div class="sep"></div>
        <div class="col">
          <label class="switch"><input type="checkbox" id="autostart"><span class="track"></span>
            <span>Lancer FlashRec au démarrage de Windows (discret, dans la zone de notification)</span></label>
          <label class="switch"><input type="checkbox" data-cfg="open_editor_after_save"><span class="track"></span>
            <span>Ouvrir l'éditeur après chaque sauvegarde</span></label>
          <label class="switch"><input type="checkbox" data-cfg="discord_presence"><span class="track"></span>
            <span>Afficher « Joue à FlashRec » sur mon profil Discord</span></label>
          <label class="switch"><input type="checkbox" data-cfg="stats_optin"><span class="track"></span>
            <span>Aider à compter les utilisateurs de FlashRec (anonyme : aucun pseudo, aucun clip, aucune info sur ton PC)</span></label>
        </div>
        <div class="row" style="margin-top:6px"><label>Nettoyer les vieux clips</label><select id="autoclean">
          <option value="0">Jamais</option><option value="7">Après 7 jours</option><option value="14">Après 14 jours</option>
          <option value="30">Après 30 jours</option><option value="60">Après 60 jours</option></select></div>
        <div class="small" style="margin:-4px 0 0 164px">Ils vont à la corbeille (récupérables). Jamais les favoris ni les clips rangés dans un groupe.</div>
      </div>
    </div>`;

  renderPc();

  // enregistrement
  for (const id of ["quality", "fps"]) {
    const el = $<HTMLSelectElement>("#" + id);
    el.value = String(cfg[id]);
    el.onchange = () => setCfg(id, id === "fps" ? Number(el.value) : el.value).then(() => toast("Enregistrement relancé avec le nouveau réglage"));
  }
  fillSources();
  $<HTMLSelectElement>("#source").onfocus = fillSources;
  document.querySelectorAll<HTMLInputElement>("input[data-cfg]").forEach((el) => {
    el.checked = !!cfg[el.dataset.cfg!];
    el.onchange = () => setCfg(el.dataset.cfg!, el.checked);
  });
  const auto = $<HTMLInputElement>("#autostart");
  auto.checked = !!cfg.autostart;
  auto.onchange = () => invoke("set_autostart", { on: auto.checked }).catch((e) => { toast(String(e)); auto.checked = !auto.checked; });
  // envoi
  const lim = $<HTMLInputElement>("#limit");
  const setLim = (v: number) => {
    v = Math.max(1, Math.min(10000, Math.round(v) || 10));
    lim.value = String(v);
    document.querySelectorAll<HTMLElement>("#lim-presets .preset").forEach((b) => b.classList.toggle("on", Number(b.dataset.mb) === v));
    if (v !== cfg.discord_limit_mb) setCfg("discord_limit_mb", v);
  };
  lim.value = String(cfg.discord_limit_mb);
  setLim(cfg.discord_limit_mb);
  lim.onchange = () => setLim(Number(lim.value));
  $("#lim-m").onclick = () => setLim(Number(lim.value) - 5);
  $("#lim-p").onclick = () => setLim(Number(lim.value) + 5);
  document.querySelectorAll<HTMLElement>("#lim-presets .preset").forEach((b) => (b.onclick = () => setLim(Number(b.dataset.mb))));
  const dir = $<HTMLInputElement>("#clipsdir");
  invoke<string>("clips_dir").then((d) => (dir.value = d));
  $("#btn-browse").onclick = async () => {
    const d = await pickDir({ directory: true, defaultPath: dir.value, title: "Dossier des clips" });
    if (typeof d === "string" && d) {
      await setCfg("clips_dir", d);
      dir.value = d;
      refreshAll();
      refreshExports();
      toast("Dossier des clips changé");
    }
  };

  const wh = $<HTMLInputElement>("#webhook");
  wh.value = cfg.discord_webhook ?? "";
  wh.onchange = async () => {
    const v = wh.value.trim();
    if (v && !isChannelLink(v) && !/^https:\/\/(ptb\.|canary\.)?discord(app)?\.com\/api\/webhooks\//.test(v)) { toast("Ce lien n'est pas un lien de salon Discord"); return; }
    await setCfg("discord_webhook", v);
    toast(v ? "Salon Discord enregistré" : "Salon Discord retiré");
  };
  $("#btn-wtest").onclick = async () => {
    const v = wh.value.trim();
    if (!v) { toast("Colle d'abord le lien du salon"); return; }
    if (isChannelLink(v)) {
      try {
        if (v !== cfg.discord_webhook) await setCfg("discord_webhook", v);
        await invoke("open_discord_channel", { link: v });
        toast("Salon ouvert dans Discord");
      } catch (e) { dialog("Test impossible", String(e), [["ok", "OK", true]]); }
      return;
    }
    try {
      await invoke("send_webhook", { path: null, message: "✅ FlashRec est relié à ce salon : les clips arriveront ici.", url: v });
      if (v !== cfg.discord_webhook) await setCfg("discord_webhook", v);
      toast("Message de test envoyé dans le salon");
    } catch (e) { dialog("Test impossible", String(e), [["ok", "OK", true]]); }
  };
  const ac = $<HTMLSelectElement>("#autoclean");
  ac.value = String(cfg.auto_clean_days ?? 0);
  ac.onchange = () => setCfg("auto_clean_days", Number(ac.value)).then(() => toast(Number(ac.value) ? "Nettoyage automatique activé" : "Nettoyage automatique désactivé"));

  // apparence
  $("#go-perso").onclick = () => go("perso");
  const modeBtns = () => document.querySelectorAll<HTMLElement>("#set-mode button").forEach((x) => x.classList.toggle("on", x.dataset.mode === (cfg.mode ?? "dark")));
  document.querySelectorAll<HTMLButtonElement>("#set-mode button").forEach((x) => (x.onclick = async () => { await setMode(x.dataset.mode!); modeBtns(); }));
  modeBtns();
  perso = initPerso({ cfg, setCfg, toast, applyBackground, applyTheme: (n) => { applyTheme(n); modeBtns(); } });
  applyBackground();

  const sel = $<HTMLSelectElement>("#theme");
  for (const [k, t] of Object.entries(THEMES as Record<string, Theme>)) sel.add(new Option(t.name, k, false, k === cfg.theme));
  sel.onchange = () => { applyTheme(sel.value); setCfg("theme", sel.value); };   // plus besoin de relancer
  const part = $<HTMLInputElement>("#particles");
  part.checked = !!cfg.particles;
  part.onchange = () => { fx.enabled = part.checked; fx.draw(); fx.setRunning(document.hasFocus()); setCfg("particles", part.checked); };
  document.querySelectorAll<HTMLButtonElement>(".keycap[data-key]").forEach((b) => wireKeycap(b, b.dataset.key!));
}

async function fillSources() {
  const sel = $<HTMLSelectElement>("#source");
  const { screens, apps } = await invoke<{ screens: { index: number; width: number; height: number; primary: boolean }[]; apps: [string, string][] }>("capture_sources");
  const cur = cfg.capture_mode === "app" && cfg.capture_exe ? "app:" + cfg.capture_exe : "screen:" + cfg.monitor;
  sel.innerHTML = "";
  const g1 = document.createElement("optgroup");
  g1.label = "Écrans";
  for (const s of screens) g1.append(new Option(`Écran ${s.index + 1} · ${s.width}×${s.height}${s.primary ? " (principal)" : ""}`, "screen:" + s.index));
  const g2 = document.createElement("optgroup");
  g2.label = "Une seule application";
  const seen = new Set<string>();
  for (const [exe, name] of apps) {
    if (seen.has(exe.toLowerCase())) continue;
    seen.add(exe.toLowerCase());
    g2.append(new Option(name, "app:" + exe));
  }
  if (cur.startsWith("app:") && !seen.has(cfg.capture_exe.toLowerCase())) g2.append(new Option(`${cfg.capture_exe} (fermée pour l'instant)`, cur));
  sel.append(g1, g2);
  sel.value = cur;
  sel.onchange = async () => {
    const [kind, v] = [sel.value.slice(0, sel.value.indexOf(":")), sel.value.slice(sel.value.indexOf(":") + 1)];
    if (kind === "screen") { await setCfg("capture_exe", ""); await setCfg("monitor", Number(v)); await setCfg("capture_mode", "screen"); }
    else { await setCfg("capture_exe", v); await setCfg("capture_mode", "app"); }
    toast(kind === "screen" ? `FlashRec filme l'écran ${Number(v) + 1}` : `FlashRec ne filme plus que ${sel.selectedOptions[0].text}`);
  };
}

// ------------------------------------------------------------------ choix d'une touche
function keyName(e: KeyboardEvent): string | null {
  if (["Control", "Shift", "Alt", "Meta", "AltGraph"].includes(e.key)) return null;
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Win");
  // nom de la touche d'après sa place sur le clavier (marche en AZERTY comme en QWERTY)
  let k = e.code;
  if (/^F\d+$/.test(k)) k = k;
  else if (k.startsWith("Key")) k = k.slice(3);
  else if (k.startsWith("Digit")) k = k.slice(5);
  else if (k.startsWith("Numpad") && /\d$/.test(k)) k = "Num" + k.slice(6);
  else k = ({ Insert: "Ins", Delete: "Del", Home: "Home", End: "End", PageUp: "PgUp", PageDown: "PgDown",
    Pause: "Pause", ScrollLock: "ScrollLock", PrintScreen: "Print", Space: "Space", Tab: "Tab", Enter: "Enter",
    Backspace: "Backspace", CapsLock: "CapsLock", NumLock: "NumLock", ContextMenu: "Menu",
    ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
    NumpadAdd: "NumAdd", NumpadSubtract: "NumSub", NumpadMultiply: "NumMul", NumpadDivide: "NumDiv",
    NumpadDecimal: "NumDec", NumpadEnter: "NumEnter",
    Minus: "Minus", Equal: "Equal", BracketLeft: "BracketLeft", BracketRight: "BracketRight", Semicolon: "Semicolon",
    Quote: "Quote", Backquote: "Backquote", Backslash: "Backslash", Comma: "Comma", Period: "Period", Slash: "Slash",
    IntlBackslash: "IntlBackslash" } as Record<string, string>)[k] ?? "";
  if (!k) return "";
  return [...parts, k].join("+");
}

/** Ce qui est affiché sur la touche : le vrai caractère du clavier de l'utilisateur quand on le connaît. */
const keyLabels: Record<string, string> = {};
const LABEL_CODES: Record<string, string> = { Minus: "Minus", Equal: "Equal", BracketLeft: "BracketLeft", BracketRight: "BracketRight",
  Semicolon: "Semicolon", Quote: "Quote", Backquote: "Backquote", Backslash: "Backslash", Comma: "Comma", Period: "Period",
  Slash: "Slash", IntlBackslash: "IntlBackslash" };
async function loadKeyLabels() {
  try {
    const map = await (navigator as any).keyboard?.getLayoutMap?.();
    if (!map) return;
    for (const l of "ABCDEFGHIJKLMNOPQRSTUVWXYZ") { const c = map.get("Key" + l); if (c) keyLabels[l] = c.toUpperCase(); }
    for (let d = 0; d <= 9; d++) { const c = map.get("Digit" + d); if (c) keyLabels[String(d)] = c.toUpperCase(); }
    for (const [code, name] of Object.entries(LABEL_CODES)) { const c = map.get(code); if (c) keyLabels[name] = c; }
    refreshKeycaps();
  } catch { /* pas grave : on garde les noms */ }
}
const NICE: Record<string, string> = { NumAdd: "Num +", NumSub: "Num −", NumMul: "Num ×", NumDiv: "Num ÷", NumDec: "Num .",
  NumEnter: "Num ↵", Up: "↑", Down: "↓", Left: "←", Right: "→", Enter: "↵", Backspace: "⌫", PgDown: "PgDn", Print: "PrtSc",
  CapsLock: "Caps", NumLock: "NumLk" };
export function keyLabel(k: string): string {
  return String(k || "").split("+").map((p) => keyLabels[p] ?? NICE[p] ?? p.replace(/^Num(\d)$/, "Num $1")).join(" + ");
}

function refreshKeycaps() {
  document.querySelectorAll<HTMLButtonElement>(".keycap[data-key]").forEach((b) => {
    if (!b.classList.contains("capturing")) b.textContent = keyLabel(cfg[b.dataset.key!]);
  });
  updateRecMenu();
}

function wireKeycap(b: HTMLButtonElement, key: string) {
  b.textContent = keyLabel(cfg[key]);
  b.onclick = () => {
    if (b.classList.contains("capturing")) return;
    b.classList.add("capturing");
    invoke("hotkeys_suspend");
    b.textContent = "Appuie sur une touche…";
    const stop = () => { invoke("hotkeys_resume"); b.classList.remove("capturing"); window.removeEventListener("keydown", onKey, true); b.blur(); refreshKeycaps(); };
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault(); e.stopPropagation();
      if (e.key === "Escape") return stop();
      const k = keyName(e);
      if (k === null) return;
      if (k === "") { b.textContent = "Touche non gérée, essaie une autre…"; return; }
      const USE: Record<string, string> = { hotkey: "sauvegarder un clip", screenshot_hotkey: "la capture d'écran" };
      const other = Object.keys(USE).find((o) => o !== key && k.toLowerCase() === String(cfg[o] ?? "").toLowerCase());
      if (other) {
        toast(`${keyLabel(k)} sert déjà pour ${USE[other]}.`);
        return stop();
      }
      const WHAT: Record<string, string> = { hotkey: "clip", screenshot_hotkey: "capture" };
      setCfg(key, k).then(() => toast(`Nouvelle touche ${WHAT[key]} : ${keyLabel(k)}`));
      stop();
    };
    window.addEventListener("keydown", onKey, true);
    b.addEventListener("blur", () => b.classList.contains("capturing") && stop(), { once: true });
  };
}

// ------------------------------------------------------------------ menu du bas : durée + touches
function updateRecMenu() {
  $("#recmenu").innerHTML = `${icon("clock", 17)}<span>${durShort(cfg.save_seconds)}  /  ${keyLabel(cfg.hotkey)}</span>`;
}

function openRecMenu(anchor?: HTMLElement) {
  document.querySelector(".pop")?.remove();
  const pop = document.createElement("div");
  pop.className = "pop";
  pop.innerHTML = `<div class="section">Durée du clip</div><div class="small" style="margin:2px 0 6px">Ce qui est gardé quand tu sauvegardes</div>
    ${DURATIONS.map((s) => `<button class="opt${s === cfg.save_seconds ? " on" : ""}" data-s="${s}">${s === cfg.save_seconds ? icon("check", 16) : ""}${durLong(s)}</button>`).join("")}
    <hr><div class="section">Touche pour sauvegarder</div><button class="keycap" data-key="hotkey"></button>
    <div class="section" style="margin-top:12px">Touche capture d'écran</div><button class="keycap" data-key="screenshot_hotkey"></button>
    <div class="small" style="margin-top:8px">Clique sur la touche, puis appuie sur celle que tu veux (Ctrl / Alt / Maj possibles). Échap annule.</div>`;
  document.body.append(pop);
  if (anchor) {
    const r = anchor.getBoundingClientRect();
    pop.style.left = `${r.right + 8}px`;
    pop.style.top = `${Math.max(8, r.top)}px`;
  } else {
    const r = $("#recmenu").getBoundingClientRect();
    pop.style.left = `${r.right - 290}px`;
    pop.style.top = `${r.top - pop.offsetHeight - 8}px`;
  }
  pop.querySelectorAll<HTMLButtonElement>(".opt").forEach((b) => (b.onclick = () => {
    setCfg("save_seconds", Number(b.dataset.s));
    updateRecMenu();
    pop.remove();
  }));
  pop.querySelectorAll<HTMLButtonElement>(".keycap").forEach((b) => wireKeycap(b, b.dataset.key!));
  setTimeout(() => {
    const close = (e: MouseEvent) => {
      if (!pop.contains(e.target as Node)) { pop.remove(); window.removeEventListener("mousedown", close, true); }
    };
    window.addEventListener("mousedown", close, true);
  });
}

// ------------------------------------------------------------------ démarrage
window.addEventListener("DOMContentLoaded", async () => {
  cfg = await invoke<Cfg>("get_config");
  if (!validBg(cfg.bg_image ?? "")) setCfg("bg_image", "");   // ancien fond fourni qui n'existe plus
  fx.enabled = !!cfg.particles;
  applyTheme(cfg.theme);
  buildNav();
  buildPages();
  buildQuick();
  go("clips");
  setLang(cfg.lang || "fr");
  initLibrary({
    toast, cfg: () => cfg, go, onGroup: renderTabs,
    openEditor: (p) => { openEditor(p); go("editor"); },
    openViewer: (c, list, from) => openViewer(c, list, from),
  });
  initViewer({
    toast, go,
    openEditor: (p) => { openEditor(p); go("editor"); },
    onChanged: () => { refreshAll(); refreshExports(); },
  });
  initEditor({
    toast, cfg: () => cfg, setCfg,
    onClose: () => { go("clips"); refreshAll(); },
    onChanged: () => { refreshAll(); refreshExports(); },
    openClip: async (p) => {
      const root = await invoke<string>("clips_dir");
      const dir = p.slice(0, p.lastIndexOf("\\"));
      const folder = dir.toLowerCase() === root.toLowerCase() ? null : dir.slice(root.length + 1);
      const c = (await invoke<any[]>("list_clips", { folder })).find((x) => x.path === p);
      if (!c) return;
      await closeEditor();
      await openViewer(c, [c]);
    },
  });
  $("#btn-min").innerHTML = icon("minus", 16);
  $("#btn-close").innerHTML = icon("close", 15);
  $("#btn-min").onclick = () => win.minimize();
  $("#btn-close").onclick = () => win.close();
  $("#btn-pause").onclick = () => invoke("toggle_pause");
  const showStatus = (s: { state: string; msg: string; desc: string }) => {
    const paused = s.state === "paused";
    $("#btn-pause").innerHTML = icon(paused ? "play" : "pause", 18);
    $("#btn-pause").title = paused ? "Reprendre l'enregistrement" : "Mettre l'enregistrement en pause";
    if (s.state === "error") { toast(s.msg, 5000); notify("error", "Problème d'enregistrement", { id: `rec-${s.msg}`, body: s.msg }); }
  };
  showStatus(await invoke("rec_status"));
  listen<{ state: string; msg: string; desc: string }>("rec-status", (e) => showStatus(e.payload));
  listen<string>("toast", (e) => toast(e.payload, 5000));
  listen("clip-saving", () => toast("Sauvegarde du clip…"));
  listen<{ path: string; duration: number }>("clip-saved", (e) => {
    toast(`Clip sauvegardé (${Math.round(e.payload.duration)} s)`);
    const p = e.payload.path;
    notify("clip", `Clip sauvegardé (${Math.round(e.payload.duration)} s)`, { quiet: true, body: p.split(/[\\/]/).pop()?.replace(/\.mp4$/i, ""), action: () => { openEditor(p); go("editor"); } });
    refreshAll();
    if (cfg.open_editor_after_save && !editorOpen()) { openEditor(e.payload.path); go("editor"); }
  });
  listen<string>("clip-failed", (e) => { toast(e.payload, 6000); notify("error", "Clip non sauvegardé", { body: e.payload }); });
  listen<number>("auto-clean", () => {
    notify("info", "Vieux clips mis à la corbeille", { body: "Nettoyage automatique (réglable dans Réglages → Comportement). Ils sont récupérables dans la corbeille de Windows." });
    refreshAll();
  });
  askReco();
  askStats();
  listen("screenshot", () => { toast("Capture d'écran enregistrée et copiée (Ctrl+V pour la coller)"); refreshCaptures(); });
  $("#recmenu").onclick = () => openRecMenu();
  updateRecMenu();
  initAccount(toast);
  initCaptures(toast);
  selftest();
  window.addEventListener("focus", () => { fx.setRunning(true); const v = $<HTMLVideoElement>("#bg-video"); if (v.getAttribute("src")) v.play().catch(() => {}); });
  window.addEventListener("blur", () => { fx.setRunning(false); $<HTMLVideoElement>("#bg-video").pause(); });
  fx.setRunning(document.hasFocus());
  document.addEventListener("contextmenu", (e) => e.preventDefault());
});

// ------------------------------------------------------------------ analyse du PC
type Analysis = {
  hw: { gpu: string; vendor: string; vram_gb: number; encoders: { h264: string | null; hevc: string | null; av1: string | null };
    cpu: string; threads: number; ram_gb: number; screen_w: number; screen_h: number; screen_hz: number; tier: string };
  reco: { fps: number; quality: string; discord_av1: boolean; why: string[] };
};
let pcInfo: Analysis | null = null;
const getPc = async () => (pcInfo ??= await invoke<Analysis>("pc_analysis"));
const QUAL: Record<string, string> = { balanced: "Équilibrée", high: "Haute", ultra: "Ultra" };
const TIER: Record<string, string> = { haut: "Puissant", moyen: "Correct", bas: "Léger" };
const go1 = (n: number) => (Math.round(n * 10) / 10).toString().replace(".", ",");

/** Réglages conseillés : [nom, conseillé, actuel, pourquoi] */
function recoRows(a: Analysis): [string, string, string, string][] {
  const r = a.reco;
  return [
    ["Fluidité", `${r.fps} images/s`, `${cfg.fps} images/s`, r.why[0]],
    ["Qualité d'image", QUAL[r.quality], QUAL[cfg.quality] ?? cfg.quality, r.why[1]],
    ["Format Discord", r.discord_av1 ? "AV1" : "H.264", cfg.discord_av1 ? "AV1" : "H.264", r.why[2]],
  ];
}
const recoApplied = (a: Analysis) => recoRows(a).every(([, x, y]) => x === y);

async function applyReco() {
  const a = await getPc();
  await setCfg("fps", a.reco.fps);
  await setCfg("quality", a.reco.quality);
  await setCfg("discord_av1", a.reco.discord_av1);
  await setCfg("reco_done", true);
  for (const id of ["quality", "fps"]) { const el = document.querySelector<HTMLSelectElement>("#" + id); if (el) el.value = String(cfg[id]); }
  renderPc();
  toast("Réglages conseillés appliqués");
}

async function renderPc() {
  const body = document.querySelector("#pc-body");
  if (!body) return;
  let a: Analysis;
  try { a = await getPc(); } catch { body.innerHTML = `<div class="small">Analyse impossible</div>`; return; }
  const h = a.hw;
  const enc = (n: string, v: string | null) => `<span class="pc-enc${v ? " ok" : ""}" title="${v ?? ""}">${v ? icon("check", 13) : "✕"} ${n}</span>`;
  const row = (l: string, v: string) => `<div class="row"><label>${l}</label><span class="pc-val">${v}</span></div>`;
  const ok = recoApplied(a);
  body.innerHTML = `
    ${row("Carte graphique", `<b>${h.gpu || "inconnue"}</b>${h.vram_gb >= 0.5 ? ` · ${h.vram_gb >= 3 ? Math.round(h.vram_gb) : go1(h.vram_gb)} Go` : ""} <span class="pc-tier ${h.tier}">${TIER[h.tier]}</span>`)}
    ${row("Encodeurs vidéo", enc("H.264", h.encoders.h264) + enc("HEVC", h.encoders.hevc) + enc("AV1", h.encoders.av1))}
    ${row("Processeur", `${h.cpu || "inconnu"} · ${h.threads} <span>threads</span>`)}
    ${row("Mémoire", `${Math.round(h.ram_gb)} Go`)}
    ${row("Écran", `${h.screen_w}×${h.screen_h} · ${h.screen_hz} Hz`)}
    <h3 class="pc-h3">Réglages conseillés</h3>
    <div class="pc-reco">${recoRows(a).map(([n, x, y, w]) => `
      <div class="pc-r${x === y ? " same" : ""}"><div class="pc-n">${n}</div><div class="pc-x"><b>${x}</b>${x === y ? ` ${icon("check", 14)}` : `<span class="small"><span>actuel</span> ${y}</span>`}</div>
      <div class="small pc-w">${w}</div></div>`).join("")}</div>
    <div class="pc-foot">
      ${ok ? `<span class="pc-done">${icon("check", 16)} Tu utilises les réglages conseillés</span>` : `<button class="btn primary" id="pc-apply">Appliquer les réglages conseillés</button>`}
      <span class="small">Analyse faite sur ton PC : rien n'est envoyé.</span>
    </div>`;
  document.querySelector<HTMLButtonElement>("#pc-apply")?.addEventListener("click", applyReco);
}

/** Une seule fois : propose les réglages conseillés pour ce PC. */
function askReco() {
  if (cfg.reco_done) return;
  setTimeout(async () => {
    if (document.querySelector(".modal-bg")) return askReco();
    const a = await getPc().catch(() => null);
    if (!a) return;
    if (recoApplied(a)) { await setCfg("reco_done", true); return; }
    const list = recoRows(a).filter(([, x, y]) => x !== y).map(([n, x, y]) => `<li><b>${n}</b><br><span>${y}</span> → <b>${x}</b></li>`).join("");
    const c = await dialog("Réglages conseillés pour ton PC",
      `<span>FlashRec a analysé ton PC. Voici ce qu'il conseille :</span><br><br>
      <b>${a.hw.gpu || "Carte graphique"}</b> · <span class="pc-tier ${a.hw.tier}">${TIER[a.hw.tier]}</span>
      <ul style="margin:10px 0 10px 18px">${list}</ul>
      <span>Tu pourras toujours changer ces réglages, ou revoir l'analyse dans Réglages → Ton PC.</span>`,
      [["no", "Garder mes réglages"], ["yes", "Appliquer", true]]);
    if (c === "cancel") return;
    if (c === "yes") await applyReco();
    else await setCfg("reco_done", true);
  }, 6_000);
}

// ------------------------------------------------------------------ auto-test (développement)
/** Une seule fois : demande si l'utilisateur veut bien être compté (anonymement). */
function askStats() {
  if (cfg.stats_optin !== null && cfg.stats_optin !== undefined) return;
  setTimeout(async () => {
    if (document.querySelector(".modal-bg")) return askStats();
    const c = await dialog("Aider FlashRec ?",
      `FlashRec peut signaler qu'il est utilisé, pour savoir combien de personnes s'en servent.<br><br>
      C'est <b>anonyme</b> : aucun pseudo, aucun clip, aucune info sur ton PC. Juste « une installation de plus » et « utilisé aujourd'hui ».<br><br>
      Tu peux changer d'avis quand tu veux dans Réglages → Comportement.`,
      [["no", "Non merci"], ["yes", "Oui, compter mon utilisation", true]]);
    if (c === "cancel") return;
    await setCfg("stats_optin", c === "yes");
    document.querySelectorAll<HTMLInputElement>('input[data-cfg="stats_optin"]').forEach((el) => (el.checked = c === "yes"));
    toast(c === "yes" ? "Merci !" : "C'est noté, rien ne sera compté");
  }, 25_000);
}

async function selftest() {
  const mode = await invoke<string>("selftest_mode");
  if (mode === "fullscreen") return selftestFs();
  if (mode === "i18n") {
    const arg = await invoke<string>("selftest_mode_arg");   // "en"
    await setCfg("bg_image", "builtin:w019"); await setCfg("bg_dim", 30); await setCfg("bg_blur", 0);
    applyTheme(cfg.theme); applyBackground();
    setLang(arg || "en");
    const { showBanner } = await import("./account");
    showBanner({ version: "2.0.2", body: ["## Nouveautés", "- Traduction en 9 langues", "- Effet verre plus transparent", "- Bouton de mise à jour en haut à droite"].join("\n"), rawJson: { notes_i18n: { en: ["Translated line one", "Translated line two"] } }, downloadAndInstall: async () => {} } as any);
    setTimeout(() => (document.querySelector("#upd-pill") as HTMLElement)?.click(), 2500);
    setTimeout(() => { document.querySelector("#upd-pop")?.remove(); go("settings"); }, 6000);
    setTimeout(() => go("about"), 9000);
    return;
  }
  if (mode === "fx") {
    // auto-test 2.2 : ARG editor | lib | settings
    const arg = await invoke<string>("selftest_mode_arg");
    await new Promise((r) => setTimeout(r, 1200));
    if (arg === "pc") {
      go("settings");
      const a = await getPc();
      await invoke("selftest_log", { msg: "pc : " + JSON.stringify(a) }).catch(() => {});
      await new Promise((r) => setTimeout(r, 7000));
      document.querySelector<HTMLButtonElement>(".modal-bg button.primary, .modal-bg .btn.primary, .modal-bg button:last-child")?.click();
      await new Promise((r) => setTimeout(r, 800));
      await invoke("selftest_log", { msg: `après : fps=${cfg.fps} qualité=${cfg.quality} av1=${cfg.discord_av1} reco_done=${cfg.reco_done}` }).catch(() => {});
      return;
    }
    if (arg === "settings") {
      go("settings");
      await new Promise((r) => setTimeout(r, 300));
      document.querySelector("#autoclean")?.scrollIntoView({ block: "center" });
      return;
    }
    if (arg === "ai" || arg === "aiview") {
      // amélioration IA du clip cod.mp4, puis lecteur avec la barre avant / après
      const log = (m: string) => invoke("selftest_log", { msg: m }).catch(() => {});
      const root = await invoke<string>("clips_dir");
      let out = root + "\\cod (IA).mp4";
      if (arg === "ai") {
        const t = performance.now();
        try { out = await invoke<string>("ai_enhance", { path: root + "\\cod.mp4", tIn: 33, tOut: 38, volumes: [1, 1, 1] }); }
        catch (err) { await log(`ERREUR ${err}`); return; }
        await log(`IA : ${out} en ${((performance.now() - t) / 1000).toFixed(1)} s`);
      }
      const c = (await invoke<any[]>("list_clips", { folder: null })).find((x) => x.path === out);
      await log(`galerie : ai_src=${c?.ai_src} ai_t=${c?.ai_t} durée=${c?.duration}`);
      await openViewer(c, [c]);
      await new Promise((r) => setTimeout(r, 1500));
      const v = document.querySelector<HTMLVideoElement>("#wt-video")!, k = document.querySelector<HTMLVideoElement>("#wt-cmp")!;
      v.pause(); v.currentTime = 2.5;
      await new Promise((r) => setTimeout(r, 1200));
      if (arg === "aiview") {
        const knob = document.querySelector<HTMLElement>("#wt-split-knob")!, st = document.querySelector("#wt-stage")!.getBoundingClientRect(), kr = knob.getBoundingClientRect();
        const ev = (t: string, x: number) => new PointerEvent(t, { bubbles: true, pointerId: 1, clientX: x, clientY: kr.top + 20 });
        knob.dispatchEvent(ev("pointerdown", kr.left + 22));
        knob.dispatchEvent(ev("pointermove", st.left + st.width * 0.3));
        knob.dispatchEvent(ev("pointerup", st.left + st.width * 0.3));
        await log(`glisser : barre à ${getComputedStyle(document.querySelector("#wt-player")!).getPropertyValue("--split")} lecture en pause=${v.paused}`);
        await new Promise((r) => setTimeout(r, 400));
      }
      await log(`lecteur : ia=${v.currentTime.toFixed(3)} original=${k.currentTime.toFixed(3)} ${v.videoWidth}x${v.videoHeight} / ${k.videoWidth}x${k.videoHeight} barre=${document.querySelector("#wt-player")!.classList.contains("cmp")}`);
      return;
    }
    if (arg === "aied") {
      const root = await invoke<string>("clips_dir");
      openEditor(root + "\\cod.mp4"); go("editor");
      const edOf = (await import("./editor"))._ed;
      for (let i = 0; i < 100 && !(edOf()?.info); i++) await new Promise((r) => setTimeout(r, 100));
      const e = edOf(); e.tin = 33; e.tout = 38; e.commit?.(); e.updatePlan?.();
      await new Promise((r) => setTimeout(r, 500));
      document.querySelector<HTMLButtonElement>("#ed-ai")!.click();   // vrai clic sur le bouton
      await new Promise((r) => setTimeout(r, 800));
      await invoke("selftest_log", { msg: `fenêtre : ${document.querySelector(".modal h2, .modal .title, .modal b")?.textContent} | ${document.querySelector(".modal")?.textContent?.slice(0, 160)}` });
      return;
    }
    if (arg === "aimb") {
      const root = await invoke<string>("clips_dir");
      try {
        const out = await invoke<string>("ai_enhance", { path: root + "\\cod.mp4", tIn: 1.5, tOut: 3, volumes: [1], motion: { a: 0, b: 6, ms: 83 } });
        await invoke("selftest_log", { msg: `SORTIE ${out}` });
      } catch (e) { await invoke("selftest_log", { msg: `SORTIE erreur ${e}` }); }
      return;
    }
    if (arg.startsWith("fxs:")) {
      // fxs:<effet>:<valeur> — vraie tuile, vrai curseur, puis capture
      const [, kind, val] = arg.split(":");
      const root = await invoke<string>("clips_dir");
      openEditor(root + "\\cod.mp4"); go("editor");
      const edOf = (await import("./editor"))._ed;
      for (let i = 0; i < 100 && !(edOf()?.info); i++) await new Promise((r) => setTimeout(r, 100));
      const e = edOf();
      e.video.currentTime = 1.6;
      await new Promise((r) => setTimeout(r, 400));
      document.querySelector<HTMLButtonElement>(`.fx-tile[data-add="${kind}"]`)!.click();
      await new Promise((r) => setTimeout(r, 300));
      const r = document.querySelector<HTMLInputElement>("#fx-props .fxslide input")!;
      r.value = val; r.dispatchEvent(new Event("input")); r.dispatchEvent(new Event("change"));
      if (kind === "motion") { await e.video.play(); await new Promise((r) => setTimeout(r, 700)); e.video.pause(); }
      await new Promise((r) => setTimeout(r, 500));
      await invoke("selftest_log", { msg: `${kind} : affiché « ${document.querySelector("#fx-props .fxval")?.textContent} » | blocs : ${e.blocks().map((b: any) => b.label).join(", ")} | export : ${JSON.stringify(e.settings("hq").effects)}` });
      return;
    }
    if (arg.startsWith("grp") || arg.startsWith("snd:")) {
      const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
      const log = (msg: string) => invoke("selftest_log", { msg });
      const q = <T extends HTMLElement>(x: string) => document.querySelector(x) as T;
      if (arg.startsWith("snd:")) {
        // snd:<fichier>|<fichier>… — vrai chemin « Choisir un son », volume très bas
        go("perso");
        await setCfg("save_sound_volume", 1);
        for (const f of arg.slice(4).split("|").filter(Boolean)) {
          q("#toast").textContent = "";
          await (window as any).__flashrecUseSound(f);
          await wait(400);
          await log(`${f.split("/").pop()} → « ${q("#toast").textContent} » nom=${q("#pz-snd-name").textContent}`);
        }
        const on = q<HTMLInputElement>("#pz-snd-on");
        on.click(); await wait(200);
        await log(`coupé : sound_on_save=${(await invoke<Cfg>("get_config")).sound_on_save}`);
        on.click(); await wait(200);
        await log(`remis : sound_on_save=${(await invoke<Cfg>("get_config")).sound_on_save}`);
        return;
      }
      const names = () => [...document.querySelectorAll("#grid .clip")].map((c) => c.getAttribute("data-name") ?? c.textContent!.replace(/\s+/g, " ").trim().slice(0, 40)).join(" | ");
      const side = () => [...document.querySelectorAll("#nav-groups .nav")].map((b) => b.textContent!.trim()).join(" | ");
      const drag = async (card: HTMLElement, to: HTMLElement) => {
        const dt = new DataTransfer();
        const ev = (el: HTMLElement, t: string) => el.dispatchEvent(new DragEvent(t, { bubbles: true, cancelable: true, dataTransfer: dt }));
        ev(card, "dragstart"); ev(to, "dragover"); ev(to, "drop"); ev(card, "dragend");
        await wait(1200);
      };
      const make = async (n: string) => {
        q("#grp-add").click(); await wait(200);
        const i = q<HTMLInputElement>(".grp-name"); i.value = n; i.dispatchEvent(new Event("input"));
        if (arg === "grpnew") return;
        q(".modal .btn.primary").click(); await wait(800);
      };
      go("clips"); await wait(800);
      await log(`départ : ${names()} / groupes : ${side()}`);
      if (arg === "grpnew") { await make("Best of"); return; }
      await make("Best of"); await make("Call of Duty");
      await log(`créés : ${side()}`);
      await drag(q("#grid .clip"), q('.nav-group[data-group="Call of Duty"]'));
      await log(`glissé : « ${q("#toast").textContent} » Mes clips : ${names()} / ${side()}`);
      if (arg === "grp1") return;
      q('.nav-group[data-group="Call of Duty"]').click(); await wait(1000);
      await log(`groupe ouvert : titre=${q("#clips-title").textContent} clips=${names()} actif=${[...document.querySelectorAll("#sidebar .nav.on")].map((b) => b.textContent).join(",")}`);
      if (arg === "grp2") return;
      if (arg === "grpmenu") {
        const c = q("#grid .clip"), r = c.getBoundingClientRect();
        c.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: r.left + 60, clientY: r.top + 60 })); await wait(200);
        [...document.querySelectorAll<HTMLElement>(".ctx button")].find((b) => /Ranger/.test(b.textContent!))!.click();
        return;
      }
      await drag(q("#grid .clip"), q('.nav[data-page="clips"]'));
      await log(`remis : « ${q("#toast").textContent} » groupe : ${names()} / ${side()}`);
      q('.nav[data-page="clips"]').click(); await wait(900);
      await log(`Mes clips : titre=${q("#clips-title").textContent} ${names()}`);
      await drag(q("#grid .clip"), q('.nav-group[data-group="Best of"]'));
      const g = q('.nav-group[data-group="Best of"]');
      g.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: 60, clientY: 300 })); await wait(200);
      [...document.querySelectorAll<HTMLElement>(".ctx button")].find((b) => /Supprimer/.test(b.textContent!))!.click(); await wait(500);
      if (arg === "grpdel") return;
      q(".modal .btn.primary").click(); await wait(1500);
      await log(`groupe supprimé, clips gardés : ${names()} / ${side()}`);
      return;
    }
    if (arg === "recipelib") {
      go("clips");
      await new Promise((r) => setTimeout(r, 600));
      [...document.querySelectorAll<HTMLElement>(".nav-group")].find((f) => f.dataset.group === "edit")?.click();
      return;
    }
    if (arg === "lib") {
      const cards = [...document.querySelectorAll<HTMLElement>("#grid .clip")];
      cards[1]?.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true }));
      cards[0]?.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true }));
      return;
    }
    const dir = await invoke<string>("clips_dir");
    const edOf = (await import("./editor"))._ed;
    try {
      openEditor(dir + "\\edit\\nouveau.mp4"); go("editor");
      for (let i = 0; i < 100 && !(edOf()?.info); i++) await new Promise((r) => setTimeout(r, 100));
    } catch (err) { await invoke("selftest_log", { msg: `ERREUR ${err}` }); }
    await new Promise((r) => setTimeout(r, 1200));
    const ed = edOf();
    ed.fx = { blur: [[0.02, 0.05, 0.3, 0.25, 0.5, 2.5], [0.6, 0.7, 0.3, 0.2, 2, 5]], slow: { a: 1.5, b: 3.5, k: 0.5 }, zoom: { a: 2.5, b: 4.5, z: 2, cx: 0.7, cy: 0.6 } };
    ed.sel = { kind: "blur", i: 0 };
    if (arg === "zoomtl") { ed.tz = 3; ed.t0 = 1; }
    ed.commit(); ed.fxChanged();
    ed.seek(arg === "zoom" ? 3.0 : 0.3);
    await new Promise((r) => setTimeout(r, 800));
    ed.layoutTl?.();
    if (arg.startsWith("recipe")) {
      // montage sans copie : création, galerie, lecteur, réouverture, vraie vidéo
      const log = (m: string) => invoke("selftest_log", { msg: m }).catch(() => {});
      ed.tin = 1; ed.tout = 4.5; ed.commit();
      await log(`modifié=${ed.modified()}`);
      const ok = await ed.saveRecipe();
      const rp: string = ed.recipePath;
      await log(`recette=${ok} ${rp}`);
      const rr = await invoke<any>("read_recipe", { path: rp });
      await log("contenu=" + JSON.stringify(rr.recipe));
      const list = await invoke<any[]>("list_clips", { folder: "edit" });
      const m = list.find((c) => c.path === rp);
      await log(`galerie : trouvé=${!!m} durée=${m?.duration?.toFixed(2)} taille=${m?.size} o src=${m?.src}`);
      await log(`dépendants=${(await invoke<string[]>("clip_dependents", { path: dir + "\\edit\\nouveau.mp4" })).length}`);
      await log(`modifié après enregistrement=${ed.modified()}`);
      await closeEditor();
      if (arg === "recipe") {
        await invoke<[string, number]>("clip_thumb", { path: rp });
        const m2 = (await invoke<any[]>("list_clips", { folder: "edit" })).find((c) => c.path === rp);
        await openViewer(m2, [m2]);
        await new Promise((r) => setTimeout(r, 1500));
        const v = document.querySelector<HTMLVideoElement>("#wt-video")!;
        v.pause(); v.currentTime = 3.0;
        await new Promise((r) => setTimeout(r, 900));
        await log(`lecteur : temps=${v.currentTime.toFixed(2)} affiché=${document.querySelector("#wt-time")?.textContent} zoom=${(document.querySelector("#wt-stage") as HTMLElement).style.transform} flous visibles=${[...document.querySelectorAll<HTMLElement>(".wt-blur")].filter((d) => d.style.display !== "none").length}`);
      } else if (arg === "recipeed") {
        openEditor(rp); go("editor");
        for (let i = 0; i < 100 && !(edOf()?.info); i++) await new Promise((r) => setTimeout(r, 100));
        await new Promise((r) => setTimeout(r, 1200));
        const e2 = edOf();
        await log(`rouvert : début=${e2.tin} fin=${e2.tout} flous=${e2.fx.blur.length} ralenti=${!!e2.fx.slow} zoom=${!!e2.fx.zoom} modifié=${e2.modified()}`);
        e2.seek(3.0);
      } else if (arg === "recipemisc") {
        // renommer l'original (le montage suit), copier dans un dossier, assembler avec un montage
        const src = dir + "\\edit\\nouveau.mp4";
        const renamed = await invoke<string>("rename_clip", { path: src, name: "nouveau_renomme" });
        const r2 = await invoke<any>("read_recipe", { path: rp }).catch((e) => ({ err: String(e) }));
        await log(`renommé : source du montage=${r2.recipe?.source ?? r2.err}`);
        await invoke<string>("rename_clip", { path: renamed, name: "nouveau" });
        try { await invoke("create_folder", { name: "TestCopie" }); } catch { /* existe déjà */ }
        const cp = await invoke<string>("copy_to_folder", { path: src, folder: "TestCopie" });
        const cr = await invoke<string>("copy_to_folder", { path: rp, folder: "TestCopie" });
        const inFolder = await invoke<any[]>("list_clips", { folder: "TestCopie" });
        await log(`copie : vidéo=${cp} montage=${cr} dans le dossier=${inFolder.length} montage lisible=${!!inFolder.find((c) => c.path === cr)?.recipe}`);
        try {
          const out = await invoke<string>("make_montage", { paths: [rp, src] });
          await log(`assemblage=${out}`);
        } catch (err) { await log(`ERREUR assemblage ${err}`); }
      } else if (arg === "recipelink") {
        // copie liée dans un dossier, puis « Remplacer l'original » sur la copie : l'autre ne doit pas changer
        const src = dir + "\\edit\\nouveau.mp4";
        try { await invoke("create_folder", { name: "TestLien" }); } catch { /* existe */ }
        const cp = await invoke<string>("copy_to_folder", { path: src, folder: "TestLien" });
        const tracks = [{ index: 0, name: "Son", volume: 1 }];
        await invoke<string>("save_edit", { path: cp, tIn: 1, tOut: 3, tracks, replace: true });
        const a = await invoke<any[]>("list_clips", { folder: "edit" }), b = await invoke<any[]>("list_clips", { folder: "TestLien" });
        await log(`lien : original=${a.find((c) => c.path === src)?.size} copie remplacée=${b.find((c) => c.path === cp)?.size}`);
      } else if (arg === "recipebake") {
        try { const out = await invoke<string>("bake_recipe", { path: rp }); await log(`vidéo=${out}`); } catch (err) { await log(`ERREUR bake ${err}`); }
      }
      return;
    }
    if (arg === "drag") {
      await new Promise((r) => setTimeout(r, 300));
      const cv = ed.canvas as HTMLCanvasElement, r = cv.getBoundingClientRect(), fire = (t: string, x: number, y: number) =>
        (t === "mousedown" ? cv : window).dispatchEvent(new MouseEvent(t, { bubbles: true, clientX: r.left + x, clientY: r.top + y }));
      const drag = (x0: number, y0: number, x1: number) => { fire("mousedown", x0, y0); fire("mousemove", x1, y0); fire("mouseup", x1, y0); };
      const log = (m: string) => invoke("selftest_log", { msg: m });
      const rowY = (i: number) => 22 + 2 + i * 22 + 9;   // ralenti, zoom, flou 1, flou 2
      const f = ed.fx.blur[0], mid = (ed.t2x(f[4]) + ed.t2x(f[5])) / 2;
      await log(`flou 1 avant : ${f[4].toFixed(2)} → ${f[5].toFixed(2)}`);
      drag(mid, rowY(2), mid + ed.pps());            // déplacer d'une seconde
      await log(`flou 1 déplacé (+1 s attendu) : ${f[4].toFixed(2)} → ${f[5].toFixed(2)} ; choisi=${JSON.stringify(ed.sel)}`);
      const xb = ed.t2x(f[5]);
      drag(xb - 2, rowY(2), xb - 2 + ed.pps() * 0.5);  // étirer la fin d'une demi-seconde
      await log(`flou 1 étiré (fin +0,5 s attendu) : ${f[4].toFixed(2)} → ${f[5].toFixed(2)}`);
      const xs = ed.t2x(ed.fx.slow.a);
      drag(xs + 2, rowY(0), xs + 2 - ed.pps() * 0.5); // début du ralenti 0,5 s plus tôt
      await log(`ralenti début (1,00 attendu) : ${ed.fx.slow.a.toFixed(2)} → ${ed.fx.slow.b.toFixed(2)}`);
      const fy = ed.fy() + 20, xi = ed.t2x(ed.tin);
      drag(xi + 3, fy, xi + 3 + ed.pps());            // poignée de début du clip
      await log(`découpe début (~1 s attendu) : ${ed.tin.toFixed(2)}`);
      ed.onKey(new KeyboardEvent("keydown", { key: "Delete" }));
      await log(`après Suppr : ${ed.fx.blur.length} zone(s) floue(s), choisi=${JSON.stringify(ed.sel)}`);
      ed.zoomTl(4); await log(`zoom frise : ${ed.tz.toFixed(1)} t0=${ed.t0.toFixed(2)}`);
      return;
    }
    const st = document.querySelector<HTMLElement>("#ed-stage")!;
    await invoke("selftest_log", { msg: `fx : transform=${st.style.transform || "aucun"} rate=${ed.video.playbackRate} boîtes=${document.querySelectorAll(".fx-box").length} estimation=${document.querySelector("#ed-est")?.textContent}` });
    return;
  }
  if (mode === "profile") {
    // auto-test : ouvre la carte de profil Discord
    await new Promise((r) => setTimeout(r, 1500));
    document.querySelector<HTMLElement>(".acct")?.click();
    return;
  }
  if (mode === "security") {
    // auto-test : ouvre « Ta sécurité » sur l'écran n° ARG (sans défilement automatique)
    document.querySelector<HTMLElement>('.nav[data-page="about"]')?.click();
    await new Promise((r) => setTimeout(r, 400));
    const arg = await invoke<string>("selftest_mode_arg");
    if (arg === "card") return;   // seulement la page, pour voir le bouton
    const measure = arg === "fps";
    (window as any).__secTest = true;   // la fenêtre de test n'a jamais le focus
    document.querySelector<HTMLElement>("#sec-open")?.click();
    if (measure) {
      // chaque écran : animations en cours dès l'affichage ? images par seconde et à-coups (> 50 ms)
      for (let k = 0; k < 7; k++) {
        await new Promise((r) => setTimeout(r, 150));
        const st = document.querySelector("#sec-stage")!;
        const anims = st.getAnimations({ subtree: true });
        const running = anims.filter((a) => a.playState === "running").length;
        const t0 = performance.now(); let frames = 0, last = t0, worst = 0, jank = 0;
        await new Promise<void>((done) => { const f = (t: number) => { frames++; const d = t - last; worst = Math.max(worst, d); if (d > 50) jank++; last = t; if (t - t0 < 2500) requestAnimationFrame(f); else done(); }; requestAnimationFrame(f); });
        await invoke("selftest_log", { msg: `écran ${k + 1} : ${running}/${anims.length} animations en route après 0,15 s · ${(frames / 2.5).toFixed(0)} i/s · pire image ${worst.toFixed(0)} ms · à-coups ${jank}` });
        document.querySelector<HTMLElement>("#sec-next")?.click();
      }
      (window as any).__secTest = false;
      window.dispatchEvent(new Event("blur"));
      await new Promise((r) => setTimeout(r, 200));
      const st = document.querySelector("#sec-stage")!;
      const anims = st.getAnimations({ subtree: true });
      await invoke("selftest_log", { msg: `appli en arrière-plan : ${anims.filter((a) => a.playState === "running").length}/${anims.length} animations en route` });
      await invoke("selftest_log", { msg: "FIN actions" });
      return;
    }
    const n = Number(arg) || 0;
    for (let i = 0; i < n; i++) document.querySelector<HTMLElement>("#sec-next")?.click();
    return;
  }
  if (mode === "actions") {
    // auto-test : refait les actions qui fermaient l'appli (changer la cible, export Discord), en boucle
    const log = (m: string) => invoke("selftest_log", { msg: m });
    const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const src = await invoke<{ screens: { index: number }[]; apps: [string, string][] }>("capture_sources");
    await log(`sources : ${src.screens.length} écrans, ${src.apps.length} applis`);
    for (let i = 0; i < 14; i++) {
      const only = await invoke<string>("selftest_mode_arg");   // "screen" : seulement l'écran
      const app = only === "screen" ? undefined : src.apps[i % Math.max(1, src.apps.length)];
      if (app) { await setCfg("capture_exe", app[0]); await setCfg("capture_mode", "app"); await log(`cible -> ${app[1]}`); }
      await pause(i % 3 === 0 ? 150 : 1200);   // parfois très vite, comme un utilisateur qui fait défiler la liste
      await setCfg("capture_exe", ""); await setCfg("monitor", 0); await setCfg("capture_mode", "screen");
      await log("cible -> écran"); await pause(800);
      await invoke("rec_sources");
    }
    // autres actions qui relancent ou touchent la capture
    for (let i = 0; i < 3; i++) {
      await invoke("toggle_pause"); await pause(300); await invoke("toggle_pause"); await log("pause / reprise");
      await setCfg("fps", i % 2 ? 30 : 60); await setCfg("quality", i % 2 ? "balanced" : "high"); await log("i/s + qualité changées");
      await pause(2500);
      await invoke("save_clip"); await log("clip demandé");
      await invoke("take_screenshot"); await log("capture demandée");
      await pause(1500);
    }
    await setCfg("fps", 60); await setCfg("quality", "high");
    const clips = await invoke<{ path: string }[]>("list_clips", { folder: null });
    for (const c of clips.slice(0, 3)) {
      const t = Date.now();
      try {
        const ed = await invoke<{ info: { duration: number; tracks: string[] } }>("editor_open", { path: c.path });
        const settings = { preset: "discord", t_in: 0, t_out: ed.info.duration, volumes: ed.info.tracks.map(() => 1), target_mb: 10, height: null, fps: null, priority: "sharp", sharpen: false, codec: "h264", cq: 18 };
        const plan = await invoke<Record<string, unknown>>("export_plan", { path: c.path, settings });
        await log(`${c.path.split(/[\\/]/).pop()} ${ed.info.duration.toFixed(1)} s, ${ed.info.tracks.length} pistes, plan ${JSON.stringify(plan)}`);
        const r = await invoke<[string, number]>("export_clip", { path: c.path, settings });
        await log(`export discord OK ${(r[1] / 1e6).toFixed(2)} Mo en ${Date.now() - t} ms`);
      } catch (e) { await log(`export discord erreur : ${e}`); }
    }
    await log("FIN actions");
    return;
  }
  if (mode === "bell") {
    const arg = await invoke<string>("selftest_mode_arg");   // langue
    await setCfg("bg_image", "builtin:w019"); await setCfg("bg_dim", 30); await setCfg("bg_blur", 0);
    applyTheme(cfg.theme); applyBackground();
    setLang(arg || "fr");
    const { showBanner } = await import("./account");
    showBanner({ version: "2.1.3", body: "- Nouveautés", rawJson: {}, downloadAndInstall: async () => {} } as any);
    notify("clip", "Clip sauvegardé (30 s)", { quiet: true, body: "Clip_2026-12-09_18-02-11" });
    notify("error", "Clip non sauvegardé", { body: "Plus de place sur le disque D:" });
    notify("update", "Version 2.1.3 disponible", { id: "update-2.1.3", body: "Clique pour voir les nouveautés et mettre à jour", action: () => {} });
    setTimeout(() => (document.querySelector("#q-bell") as HTMLElement)?.click(), 2500);
    return;
  }
  if (mode === "strings") {
    // liste tous les textes visibles de l'interface (pour les traductions)
    setTimeout(() => {
      const out = new Set<string>();
      const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      for (let n = w.nextNode(); n; n = w.nextNode()) {
        const p = n.parentElement;
        if (!p || p.closest("script,style,svg")) continue;
        const t = (n.nodeValue ?? "").trim();
        if (/[A-Za-zÀ-ÿ]{2}/.test(t)) out.add(t);
      }
      document.querySelectorAll("[title],[placeholder],[data-tip]").forEach((el) => {
        for (const a of ["title", "placeholder", "data-tip"]) { const v = el.getAttribute(a)?.trim(); if (v && /[A-Za-zÀ-ÿ]{2}/.test(v)) out.add(v); }
      });
      document.querySelectorAll("option").forEach((o) => { const t = o.textContent?.trim(); if (t) out.add(t); });
      invoke("selftest_log", { msg: "STRINGS " + JSON.stringify([...out]) });
    }, 4000);
    return;
  }
  if (mode === "style") {
    const arg = await invoke<string>("selftest_mode_arg");   // "builtin:xxx|light"
    const [bgv, md] = arg.split("|");
    await setCfg("bg_image", bgv); await setCfg("mode", md || "dark"); await setCfg("bg_dim", 40); await setCfg("bg_blur", 0);
    applyTheme(cfg.theme); applyBackground();
    go("perso");
    setTimeout(() => { const v = $<HTMLVideoElement>("#bg-video"); invoke("selftest_log", { msg: `video src=${v.getAttribute("src")} ready=${v.readyState} paused=${v.paused} t=${v.currentTime.toFixed(2)} size=${v.videoWidth}x${v.videoHeight} display=${getComputedStyle(v).display} err=${v.error?.code}` }); }, 3000);
    setTimeout(() => go("clips"), 6000);
    setTimeout(() => { go("settings"); setTimeout(() => document.querySelector("#go-perso")?.scrollIntoView({ block: "center" }), 300); }, 13000);
    setTimeout(async () => {
      const clips = await invoke<{ path: string; name: string }[]>("list_clips", { folder: null });
      openEditor(clips.find((c) => c.name === "Clip_2026-12-08_21-06-39")!.path); go("editor");
    }, 15000);
    return;
  }
  if (mode !== "editor") return;
  const { _ed } = await import("./editor");
  const log = (m: string) => invoke("selftest_log", { msg: m });
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const until = async (f: () => any, ms = 20000) => { const t = Date.now(); while (!f() && Date.now() - t < ms) await wait(100); return f(); };
  try {
    const clips = await invoke<{ path: string; name: string }[]>("list_clips", { folder: null });
    const src = clips.find((c) => c.name === "Clip_2026-12-08_21-06-39")!;
    openEditor(src.path); go("editor");
    await until(() => _ed()?.info && _ed().buffers.length);
    const e = _ed();
    await log(`état: info=${!!e?.info} audio=${e?.buffers?.length} msg=${document.querySelector("#ed-aload")?.textContent} cache=${(document.querySelector("#ed-aload") as HTMLElement)?.style.display}`);
    await log(`ouvert: pistes=${JSON.stringify(e.names)} durée=${e.dur} audio=${e.buffers.length}`);
    e.video.play(); await wait(1500);
    await log(`lecture: t=${e.video.currentTime.toFixed(2)} sources=${e.sources.length} ctx=${e.audio.state}`);
    e.video.pause();
    e.seek(2); await wait(300); e.markIn();
    e.seek(8); await wait(300); e.markOut();
    e.toggleMic();
    await log(`découpe: ${e.tin.toFixed(2)}→${e.tout.toFixed(2)} modifié=${e.modified()} undo=${e.undoStack.length}`);
    e.undo(); await log(`après annuler: micro coupé=${e.tracks[e.names.indexOf("Micro")].muted}`);
    e.redo(); await log(`après rétablir: micro coupé=${e.tracks[e.names.indexOf("Micro")].muted}`);
    await wait(600);
    await log(`estimation: ${document.querySelector("#ed-est")!.textContent}`);
    const t0 = Date.now();
    await e.export("discord");
    await log(`export discord: ${document.querySelector("#ed-rname")?.textContent} · ${document.querySelector("#ed-rsub")?.textContent} · ${((Date.now() - t0) / 1000).toFixed(1)} s`);
    await e.export("hq");
    await log(`export HQ: ${document.querySelector("#ed-rname")?.textContent} · ${document.querySelector("#ed-rsub")?.textContent}`);
    const ok = await e.save(false);
    await log(`sauvegarde copie: ${ok} → ${e.path}`);
    await until(() => _ed()?.info && _ed().buffers.length);
    await log(`rechargé: pistes=${JSON.stringify(_ed().names)} durée=${_ed().dur.toFixed(2)}`);
    await log("FIN");
  } catch (err) {
    await log(`ERREUR: ${err}`);
  }
}

async function selftestFs() {
  const { _ed } = await import("./editor");
  const log = (m: string) => invoke("selftest_log", { msg: m });
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  try {
    const clips = await invoke<{ path: string; name: string }[]>("list_clips", { folder: null });
    openEditor(clips.find((c) => c.name === "Clip_2026-12-08_21-06-39")!.path); go("editor");
    for (let i = 0; i < 200 && !(_ed()?.info); i++) await wait(100);
    const e = _ed();
    await wait(800);
    await e.toggleFullscreen();
    await wait(1200);
    const r = (document.querySelector("#ed-vbox") as HTMLElement).getBoundingClientRect();
    const bar = getComputedStyle(document.querySelector(".fs-bar")!).display;
    await log(`plein écran: fenêtre=${await win.isFullscreen()} vidéo=${Math.round(r.width)}x${Math.round(r.height)} écran=${screen.width}x${screen.height} barre=${bar}`);
    e.onKey(new KeyboardEvent("keydown", { key: "Escape" }));
    await wait(1200);
    const r2 = (document.querySelector("#ed-vbox") as HTMLElement).getBoundingClientRect();
    await log(`après Échap: fenêtre=${await win.isFullscreen()} vidéo=${Math.round(r2.width)}x${Math.round(r2.height)} éditeur ouvert=${!!_ed()}`);
    await log("FIN");
  } catch (err) { await log(`ERREUR: ${err}`); }
}