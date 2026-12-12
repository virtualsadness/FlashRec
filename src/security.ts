// « Ta sécurité » : explication animée, en mots simples, de ce que FlashRec fait (et ne fait pas).
// Chaque écran = un schéma animé + une phrase + une preuve que chacun peut vérifier.
// Tout ce qui est dit ici correspond au code : n'ajouter une promesse que si elle est vraie.
import { invoke } from "@tauri-apps/api/core";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { icon } from "./icons";

const DOWNLOADS = "https://github.com/virtualsadness/FlashRec-releases/releases/latest";

type Scene = { id: string; title: string; text: string; proof: string; stage: string; action?: [string, () => void] };

const dots = (n: number, cls = "sc-dot") => Array.from({ length: n }, (_, i) => `<i class="${cls}" style="animation-delay:-${(i * 0.45).toFixed(2)}s"></i>`).join("");

const SCENES: Scene[] = [
  {
    id: "local",
    title: "Tes clips restent sur ton PC",
    text: "FlashRec filme ton écran et range les clips dans un dossier de ton ordinateur. Rien n'est envoyé sur internet, sauf un clip que tu choisis d'envoyer dans ton salon Discord.",
    proof: "Preuve : ouvre ton dossier de clips, tout est là.",
    stage: `
      <div class="sc-row">
        <div class="sc-node">${icon("camera", 30)}<span>Ton écran</span></div>
        <div class="sc-flow">${dots(4)}</div>
        <div class="sc-node hot">${icon("bolt", 30)}<span>FlashRec</span></div>
        <div class="sc-flow">${dots(4)}</div>
        <div class="sc-node ok">${icon("folder", 30)}<span>Ton dossier</span></div>
      </div>
      <div class="sc-cloud">${icon("globe", 28)}<span>Internet</span><b class="sc-x">${icon("close", 22)}</b></div>`,
    action: ["Ouvrir mon dossier de clips", async () => openPath(await invoke<string>("clips_dir")).catch(() => {})],
  },
  {
    id: "net",
    title: "Deux connexions seulement, et tu sais lesquelles",
    text: "FlashRec parle à GitHub pour les mises à jour, et à Discord pour ta connexion, ton statut « Joue à FlashRec » et les clips que tu envoies dans ton salon. Le compteur d'utilisateurs, seulement si tu l'acceptes, télécharge juste un fichier vide sur GitHub. C'est tout.",
    proof: "Pas de publicité, pas de pistage, pas de serveur caché.",
    stage: `
      <div class="sc-net">
        <svg class="sc-wires" viewBox="0 0 560 220">
          <line class="ok" x1="280" y1="110" x2="80" y2="38"/><line class="ok" x1="280" y1="110" x2="480" y2="38"/>
          <line class="no" x1="280" y1="110" x2="70" y2="182"/><line class="no" x1="280" y1="110" x2="490" y2="182"/>
        </svg>
        <div class="sc-node hot center">${icon("bolt", 30)}<span>FlashRec</span></div>
        <div class="sc-node ok n1">${icon("upcircle", 24)}<span>GitHub · mises à jour</span></div>
        <div class="sc-node ok n2">${icon("discord", 24)}<span>Discord · ton profil</span></div>
        <div class="sc-node no n3">${icon("close", 20)}<span>Publicité</span></div>
        <div class="sc-node no n4">${icon("close", 20)}<span>Pistage</span></div>
      </div>`,
  },
  {
    id: "signed",
    title: "Des mises à jour signées",
    text: "Chaque mise à jour porte une signature secrète. FlashRec la vérifie avant d'installer : une fausse mise à jour serait refusée.",
    proof: "Seul le créateur de FlashRec possède la clé qui signe.",
    stage: `
      <div class="sc-row">
        <div class="sc-pkg good">${icon("upcircle", 26)}<span>Vraie mise à jour</span></div>
        <div class="sc-gate">${icon("shield", 40)}<span>Vérification</span></div>
        <div class="sc-node ok">${icon("check", 30)}<span>Installée</span></div>
      </div>
      <div class="sc-row sc-fake">
        <div class="sc-pkg bad">${icon("bug", 26)}<span>Fausse mise à jour</span></div>
        <div class="sc-stop">${icon("close", 22)}<span>Signature invalide : refusée</span></div>
      </div>`,
  },
  {
    id: "discord",
    title: "Discord : jamais ton mot de passe",
    text: "La connexion se fait sur le vrai site discord.com. FlashRec reçoit seulement ton profil public : pseudo, avatar, bannière et badges.",
    proof: "Il ne peut ni lire tes messages, ni écrire à ta place, ni voir tes serveurs.",
    stage: `
      <div class="sc-row">
        <div class="sc-win">
          <div class="sc-win-bar"><i></i><i></i><i></i><span>discord.com</span></div>
          <div class="sc-field">${icon("lock", 14)}<span>••••••••</span></div>
          <div class="sc-btn">Autoriser</div>
        </div>
        <div class="sc-flow">${dots(3)}</div>
        <div class="sc-give">
          <div class="sc-yes">${icon("check", 16)}<span>Pseudo</span></div>
          <div class="sc-yes">${icon("check", 16)}<span>Avatar</span></div>
          <div class="sc-nope">${icon("close", 16)}<span>Mot de passe</span></div>
          <div class="sc-nope">${icon("close", 16)}<span>Messages</span></div>
          <div class="sc-nope">${icon("close", 16)}<span>Serveurs</span></div>
        </div>
      </div>`,
  },
  {
    id: "keys",
    title: "Le clavier : seulement tes raccourcis",
    text: "Comme « appuyer pour parler » sur Discord, FlashRec regarde si tu appuies sur ta touche de clip. Les autres touches sont ignorées aussitôt.",
    proof: "Rien de ce que tu tapes n'est enregistré ni envoyé.",
    stage: `
      <div class="sc-keys">
        ${["Z", "Q", "S", "D", "A", "E"].map((k, i) => `<span class="sc-key" style="animation-delay:${(i * 0.25 - 3.2).toFixed(2)}s">${k}</span>`).join("")}
        <span class="sc-key hit">F9</span>
        ${["Espace", "R"].map((k, i) => `<span class="sc-key" style="animation-delay:${(2.1 + i * 0.3 - 3.2).toFixed(2)}s">${k}</span>`).join("")}
      </div>
      <div class="sc-bin">${icon("trash", 18)}<span>Touches ignorées, rien n'est gardé</span></div>
      <div class="sc-saved">${icon("film", 18)}<span>F9 : clip sauvegardé</span></div>`,
  },
  {
    id: "admin",
    title: "Pas besoin d'être administrateur",
    text: "FlashRec s'installe dans ton dossier personnel. Il ne demande aucun droit spécial et ne peut pas modifier Windows.",
    proof: "Pour le supprimer : Paramètres Windows, puis Applications.",
    stage: `
      <div class="sc-row">
        <div class="sc-house">
          <div class="sc-room ok">${icon("bolt", 22)}<span>Ton dossier personnel</span></div>
          <div class="sc-room lock">${icon("lock", 22)}<span>Windows (protégé)</span></div>
        </div>
        <div class="sc-shield">${icon("shield", 58)}</div>
      </div>`,
  },
  {
    id: "open",
    title: "Une seule page officielle",
    text: "FlashRec et ses mises à jour viennent uniquement de la page officielle sur GitHub. Si quelqu'un t'envoie FlashRec par un autre lien, ne l'installe pas.",
    proof: "Si Windows affiche « Windows a protégé votre ordinateur », c'est parce que FlashRec n'a pas de certificat payant, pas parce qu'il est dangereux.",
    stage: `
      <div class="sc-row">
        <div class="sc-node ok">${icon("shield", 30)}<span>Page officielle</span></div>
        <div class="sc-flow">${dots(4)}</div>
        <div class="sc-node hot">${icon("bolt", 30)}<span>FlashRec</span></div>
      </div>
      <div class="sc-cloud">${icon("globe", 28)}<span>Lien inconnu</span><b class="sc-x">${icon("close", 22)}</b></div>`,
    action: ["Ouvrir la page officielle", () => openUrl(DOWNLOADS).catch(() => {})],
  },
];

export function securityCardHtml(): string {
  return `
    <div class="sec-card" id="sec-open" role="button" tabindex="0">
      <div class="sec-ico">${icon("shield", 30)}</div>
      <div class="sec-txt"><b>Ta sécurité</b><span>Ce que FlashRec fait, et ne fait pas, avec ton PC</span></div>
      <span class="grow"></span>
      <span class="btn ghost" style="margin:0">${icon("play", 15)}<span>Voir en 1 minute</span></span>
    </div>`;
}

let timer = 0;

export function openSecurity() {
  document.querySelector("#sec-pop")?.remove();
  const pop = document.createElement("div");
  pop.id = "sec-pop";
  pop.innerHTML = `
    <div class="sec-box">
      <button class="sec-close iconbtn" title="Fermer">${icon("close", 18)}</button>
      <div class="sec-kicker">${icon("shield", 15)}<span>Ta sécurité</span></div>
      <div class="sec-stage" id="sec-stage"></div>
      <div class="sec-copy">
        <h2 id="sec-title"></h2>
        <p id="sec-text"></p>
        <div class="sec-proof">${icon("check", 15)}<span id="sec-proof"></span></div>
        <div id="sec-act"></div>
      </div>
      <div class="sec-nav">
        <button class="iconbtn" id="sec-prev" title="Précédent">${icon("back", 18)}</button>
        <div class="sec-dots">${SCENES.map((_, i) => `<button class="sec-pip" data-i="${i}"><i></i></button>`).join("")}</div>
        <button class="iconbtn" id="sec-next" title="Suivant">${icon("chev", 18)}</button>
      </div>
    </div>`;
  document.body.append(pop);
  let cur = 0;
  let paused = false;
  const show = (i: number) => {
    cur = (i + SCENES.length) % SCENES.length;
    const s = SCENES[cur];
    const st = pop.querySelector<HTMLElement>("#sec-stage")!;
    st.className = `sec-stage st-${s.id}`;
    st.innerHTML = s.stage; // nouveau contenu = les animations repartent de zéro
    st.classList.toggle("idle", (document.hidden || !document.hasFocus()) && (window as any).__secTest !== true);
    pop.querySelector("#sec-title")!.textContent = s.title;
    pop.querySelector("#sec-text")!.textContent = s.text;
    pop.querySelector("#sec-proof")!.textContent = s.proof;
    const act = pop.querySelector<HTMLElement>("#sec-act")!;
    act.innerHTML = "";
    if (s.action) {
      const b = document.createElement("button");
      b.className = "btn";
      b.style.margin = "0";
      b.textContent = s.action[0];
      b.onclick = s.action[1];
      act.append(b);
    }
    pop.querySelectorAll<HTMLElement>(".sec-pip").forEach((p, k) => {
      p.classList.toggle("on", k === cur);
      p.classList.toggle("done", k < cur);
    });
    pop.querySelector(".sec-box")!.classList.remove("swap");
    void (pop.querySelector(".sec-box") as HTMLElement).offsetWidth;
    pop.querySelector(".sec-box")!.classList.add("swap");
  };
  // les animations ne tournent que si on les voit : FlashRec au premier plan et fenêtre affichée
  const stage = () => pop.querySelector<HTMLElement>("#sec-stage");
  const visible = () => (!document.hidden && document.hasFocus()) || (window as any).__secTest === true;
  const sync = () => stage()?.classList.toggle("idle", !visible());
  window.addEventListener("focus", sync);
  window.addEventListener("blur", sync);
  document.addEventListener("visibilitychange", sync);
  // le fond vidéo derrière ne sert à rien pendant ce temps : on le met en pause (moins de travail = plus fluide)
  const bgv = document.querySelector<HTMLVideoElement>("#bg-video");
  const bgWasPlaying = !!bgv && !bgv.paused;
  bgv?.pause();
  const close = () => {
    clearInterval(timer);
    pop.classList.add("out");
    setTimeout(() => pop.remove(), 200);
    document.removeEventListener("keydown", onKey);
    window.removeEventListener("focus", sync);
    window.removeEventListener("blur", sync);
    document.removeEventListener("visibilitychange", sync);
    if (bgv && bgWasPlaying && document.hasFocus()) bgv.play().catch(() => {});
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") close();
    else if (e.key === "ArrowRight") show(cur + 1);
    else if (e.key === "ArrowLeft") show(cur - 1);
  };
  document.addEventListener("keydown", onKey);
  pop.onclick = (e) => { if (e.target === pop) close(); };
  pop.querySelector<HTMLElement>(".sec-close")!.onclick = close;
  pop.querySelector<HTMLElement>("#sec-prev")!.onclick = () => show(cur - 1);
  pop.querySelector<HTMLElement>("#sec-next")!.onclick = () => show(cur + 1);
  pop.querySelectorAll<HTMLElement>(".sec-pip").forEach((p) => (p.onclick = () => show(Number(p.dataset.i))));
  const box = pop.querySelector<HTMLElement>(".sec-box")!;
  // souris dessus : on laisse le temps de lire (pas de passage à l'écran suivant), l'animation continue
  box.onmouseenter = () => { paused = true; };
  box.onmouseleave = () => { paused = false; };
  clearInterval(timer);
  // défile tout seul (8 s par écran), sauf quand la souris est dessus pour lire tranquillement
  let left = 8000;
  timer = window.setInterval(() => {
    if (!document.body.contains(pop)) return clearInterval(timer);
    if (paused || !visible()) return;
    left -= 100;
    if (left <= 0) { left = 8000; if (cur < SCENES.length - 1) show(cur + 1); else clearInterval(timer); }
    pop.querySelector<HTMLElement>(".sec-pip.on i")?.style.setProperty("--p", `${100 - left / 80}%`);
  }, 100);
  const resetTimer = () => { left = 8000; };
  pop.querySelectorAll("button").forEach((b) => b.addEventListener("click", resetTimer));
  show(0);
  sync();
}

export function initSecurity() {
  const c = document.querySelector<HTMLElement>("#sec-open");
  if (!c) return;
  c.onclick = openSecurity;
  c.onkeydown = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openSecurity(); } };
}
