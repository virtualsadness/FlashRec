// Traduction de l'interface : l'appli est écrite en français, et ce module remplace les textes affichés
// (et les infobulles) par ceux de la langue choisie, y compris ceux qui apparaissent plus tard.
import { T, COLS, LANGS } from "./i18n-data";

export { LANGS };
let lang = "fr";
let col = -1;
const ATTRS = ["title", "placeholder", "data-tip", "aria-label"];
/** texte d'origine (français) et texte posé, par nœud de texte */
const textMem = new WeakMap<Node, { src: string; out: string }>();
const attrMem = new WeakMap<Element, Record<string, { src: string; out: string }>>();
const norm = (s: string) => s.replace(/\s+/g, " ").trim();
const DICT = new Map<string, string[]>(Object.entries(T).map(([k, v]) => [norm(k), v]));

export function currentLang() { return lang; }

// ---- textes variables (heures, tailles, nombres…)
type W = { now: string; ago: (n: string) => string; today: (t: string) => string; yest: (t: string) => string; mb: string; gb: string;
  clips: (n: number) => string; avail: (v: string) => string; last: (t: string) => string; tracks: (n: string) => string;
  saved: (n: string) => string; folder: (n: string) => string; drop: string };
const WORDS: Record<string, W> = {
  zh: { now: "刚刚", ago: (n) => `${n} 分钟前`, today: (t) => `今天 ${t}`, yest: (t) => `昨天 ${t}`, mb: "MB", gb: "GB", clips: (n) => `${n} 个剪辑`, avail: (v) => `版本 ${v} 可用`, last: (t) => `上次检查：${t}`, tracks: (n) => `声音：${n} 条音轨`, saved: (n) => `剪辑已保存（${n} 秒）`, folder: (n) => `${n} 个剪辑`, drop: "把剪辑拖到这里即可复制" },
  en: { now: "just now", ago: (n) => `${n} min ago`, today: (t) => `today ${t}`, yest: (t) => `yesterday ${t}`, mb: "MB", gb: "GB", clips: (n) => `${n} clip${n > 1 ? "s" : ""}`, avail: (v) => `Version ${v} available`, last: (t) => `Last check: ${t}`, tracks: (n) => `Sound: ${n} tracks`, saved: (n) => `Clip saved (${n} s)`, folder: (n) => `${n} clip${n === "1" ? "" : "s"}`, drop: "Drop a clip here to copy it" },
  ko: { now: "방금", ago: (n) => `${n}분 전`, today: (t) => `오늘 ${t}`, yest: (t) => `어제 ${t}`, mb: "MB", gb: "GB", clips: (n) => `클립 ${n}개`, avail: (v) => `버전 ${v} 사용 가능`, last: (t) => `마지막 확인: ${t}`, tracks: (n) => `소리: 트랙 ${n}개`, saved: (n) => `클립 저장됨 (${n}초)`, folder: (n) => `클립 ${n}개`, drop: "클립을 여기로 끌어 복사" },
  ru: { now: "только что", ago: (n) => `${n} мин назад`, today: (t) => `сегодня ${t}`, yest: (t) => `вчера ${t}`, mb: "МБ", gb: "ГБ", clips: (n) => `клипов: ${n}`, avail: (v) => `Доступна версия ${v}`, last: (t) => `Последняя проверка: ${t}`, tracks: (n) => `Звук: дорожек ${n}`, saved: (n) => `Клип сохранён (${n} с)`, folder: (n) => `клипов: ${n}`, drop: "Перетащи клип сюда, чтобы скопировать" },
  ja: { now: "たった今", ago: (n) => `${n}分前`, today: (t) => `今日 ${t}`, yest: (t) => `昨日 ${t}`, mb: "MB", gb: "GB", clips: (n) => `${n} クリップ`, avail: (v) => `バージョン ${v} があります`, last: (t) => `最終確認：${t}`, tracks: (n) => `音声：${n} トラック`, saved: (n) => `クリップを保存しました（${n}秒）`, folder: (n) => `${n} クリップ`, drop: "ここにクリップをドロップしてコピー" },
  de: { now: "gerade eben", ago: (n) => `vor ${n} Min.`, today: (t) => `heute ${t}`, yest: (t) => `gestern ${t}`, mb: "MB", gb: "GB", clips: (n) => `${n} Clip${n > 1 ? "s" : ""}`, avail: (v) => `Version ${v} verfügbar`, last: (t) => `Zuletzt geprüft: ${t}`, tracks: (n) => `Ton: ${n} Spuren`, saved: (n) => `Clip gespeichert (${n} s)`, folder: (n) => `${n} Clip${n === "1" ? "" : "s"}`, drop: "Clip hierher ziehen, um ihn zu kopieren" },
  tw: { now: "剛剛", ago: (n) => `${n} 分鐘前`, today: (t) => `今天 ${t}`, yest: (t) => `昨天 ${t}`, mb: "MB", gb: "GB", clips: (n) => `${n} 個剪輯`, avail: (v) => `版本 ${v} 可用`, last: (t) => `上次檢查：${t}`, tracks: (n) => `聲音：${n} 條音軌`, saved: (n) => `剪輯已儲存（${n} 秒）`, folder: (n) => `${n} 個剪輯`, drop: "把剪輯拖到這裡即可複製" },
  tr: { now: "az önce", ago: (n) => `${n} dk önce`, today: (t) => `bugün ${t}`, yest: (t) => `dün ${t}`, mb: "MB", gb: "GB", clips: (n) => `${n} klip`, avail: (v) => `Sürüm ${v} mevcut`, last: (t) => `Son denetim: ${t}`, tracks: (n) => `Ses: ${n} parça`, saved: (n) => `Klip kaydedildi (${n} sn)`, folder: (n) => `${n} klip`, drop: "Kopyalamak için klibi buraya bırak" },
};
const LOCALE: Record<string, string> = { zh: "zh-CN", en: "en-US", ko: "ko-KR", ru: "ru-RU", ja: "ja-JP", de: "de-DE", tw: "zh-TW", tr: "tr-TR", fr: "fr-FR" };
const SCREEN: Record<string, [string, string]> = { zh: ["屏幕", "主屏幕"], en: ["Screen", "primary"], ko: ["화면", "기본"], ru: ["Экран", "основной"],
  ja: ["画面", "メイン"], de: ["Bildschirm", "Hauptbildschirm"], tw: ["螢幕", "主螢幕"], tr: ["Ekran", "birincil"] };
const FOND: Record<string, string> = { zh: "壁纸", en: "Wallpaper", ko: "배경화면", ru: "Обои", ja: "壁紙", de: "Hintergrund", tw: "桌布", tr: "Duvar kağıdı" };
const UPDATED: Record<string, (v: string) => string> = {
  zh: (v) => `FlashRec 已更新到 ${v} 版`, en: (v) => `FlashRec updated to version ${v}`, ko: (v) => `FlashRec가 버전 ${v}(으)로 업데이트됨`,
  ru: (v) => `FlashRec обновлён до версии ${v}`, ja: (v) => `FlashRec をバージョン ${v} に更新しました`, de: (v) => `FlashRec auf Version ${v} aktualisiert`,
  tw: (v) => `FlashRec 已更新到 ${v} 版`, tr: (v) => `FlashRec ${v} sürümüne güncellendi`,
};
const MOIS = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

function one(s: string): string | null {
  const d = DICT.get(s);
  if (d) return d[col] || null;
  const w = WORDS[lang];
  let m: RegExpMatchArray | null;
  if (s === "à l'instant") return w.now;
  if ((m = s.match(/^Fond (\d+)$/))) return `${FOND[lang]} ${m[1]}`;
  if (s === "Glisse un clip ici pour l'y copier") return w.drop;
  if ((m = s.match(/^il y a (\d+) min$/))) return w.ago(m[1]);
  if ((m = s.match(/^Écran (\d+)$/))) return `${SCREEN[lang][0]} ${m[1]}`;
  if ((m = s.match(/^(\d+×\d+) \(principal\)$/))) return `${m[1]} (${SCREEN[lang][1]})`;
  if ((m = s.match(/^aujourd'hui (\S+)$/))) return w.today(m[1]);
  if ((m = s.match(/^hier (\S+)$/))) return w.yest(m[1]);
  if ((m = s.match(/^([\d.,]+) (Mo|Go)$/))) return `${m[1]} ${m[2] === "Mo" ? w.mb : w.gb}`;
  if ((m = s.match(/^(\d+) clips?$/))) return w.clips(Number(m[1]));
  if ((m = s.match(/^Version (\S+) disponible$/))) return w.avail(m[1]);
  if ((m = s.match(/^FlashRec mis à jour en version (\S+)$/))) return (UPDATED[lang] ?? UPDATED.en)(m[1]);
  if ((m = s.match(/^Dernière vérification : (.+)$/))) return w.last(m[1]);
  if ((m = s.match(/^Son : (\d+) pistes$/))) return w.tracks(m[1]);
  if ((m = s.match(/^Clip sauvegardé \((\d+) s\)$/))) return w.saved(m[1]);
  if ((m = s.match(/^(\d{1,2}) (\p{L}+) (\d{4})$/u)) && MOIS.includes(m[2]))
    return new Date(Number(m[3]), MOIS.indexOf(m[2]), Number(m[1])).toLocaleDateString(LOCALE[lang], { day: "numeric", month: "long", year: "numeric" });
  return null;
}

/** Traduit une phrase française ; null si inconnue. Les morceaux séparés par « · » sont traduits un par un. */
export function tr(src: string): string | null {
  if (col < 0) return null;
  const s = norm(src);
  if (!s) return null;
  const direct = one(s);
  if (direct !== null) return direct;
  if (s.includes("·") || s.includes("\n")) {
    let changed = false;
    const parts = src.split(/(\s*·\s*|\n)/).map((p, i) => {
      if (i % 2) return p;
      const t = one(norm(p));
      if (t !== null) changed = true;
      return t ?? p;
    });
    if (changed) return parts.join("");
  }
  return null;
}

function doText(n: Node) {
  if (n.parentElement?.closest("[data-no-tr]")) return; // nom choisi par l'utilisateur
  const cur = n.nodeValue ?? "";
  const mem = textMem.get(n);
  const src = mem && mem.out === cur ? mem.src : cur;
  if (!/[A-Za-zÀ-ÿ]/.test(src)) return;
  const t = tr(src);
  // garde les espaces autour du texte d'origine
  const out = t === null ? src : src.replace(/^(\s*)[\s\S]*?(\s*)$/, (_, a, b) => a + t + b);
  textMem.set(n, { src, out });
  if (out !== cur) n.nodeValue = out;
}

function doAttrs(el: Element) {
  for (const a of ATTRS) {
    const cur = el.getAttribute(a);
    if (cur == null) continue;
    const rec = attrMem.get(el) ?? {};
    const mem = rec[a];
    const src = mem && mem.out === cur ? mem.src : cur;
    const t = tr(src);
    const out = t ?? src;
    rec[a] = { src, out };
    attrMem.set(el, rec);
    if (out !== cur) el.setAttribute(a, out);
  }
}

function walk(root: Node) {
  if (root.nodeType === 3) { doText(root); return; }
  if (root.nodeType !== 1) return;
  const el = root as Element;
  if (el.closest("script,style,svg,textarea")) return;
  doAttrs(el);
  const w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, {
    acceptNode: (n) => (n.nodeType === 1 && /^(SCRIPT|STYLE|svg|TEXTAREA)$/.test((n as Element).tagName) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  for (let n = w.nextNode(); n; n = w.nextNode()) n.nodeType === 3 ? doText(n) : doAttrs(n as Element);
}

let observer: MutationObserver | null = null;
let busy = false;

/** Change la langue de toute l'interface (« fr » = texte d'origine). */
export function setLang(l: string) {
  lang = LANGS.some(([k]) => k === l) ? l : "fr";
  col = COLS.indexOf(lang);
  document.documentElement.lang = LOCALE[lang]?.slice(0, 2) ?? "fr";
  busy = true;
  walk(document.body);
  busy = false;
  if (!observer) {
    observer = new MutationObserver((list) => {
      if (busy) return;
      busy = true;
      for (const m of list) {
        if (m.type === "childList") m.addedNodes.forEach(walk);
        else if (m.type === "characterData") doText(m.target);
        else if (m.type === "attributes") doAttrs(m.target as Element);
      }
      busy = false;
    });
    observer.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ATTRS });
  }
}
