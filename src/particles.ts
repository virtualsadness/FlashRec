// Fond animé : plexus (points reliés), pétales, bulles, braises ou flocons selon le thème.
// Tourne seulement quand la fenêtre FlashRec est active ; sinon l'image est figée et ne coûte rien.

type Pt = { x: number; y: number; vx: number; vy: number; r: number; a: number; spin: number };

export class Particles {
  private ctx: CanvasRenderingContext2D;
  private pts: Pt[] = [];
  private fx = "plexus";
  private accent = "#e3202f";
  private accent2 = "#ff4a57";
  private bg = "#060608";
  private sprite: HTMLCanvasElement | null = null;
  private raf = 0;
  private last = 0;
  private running = false;
  enabled = true;
  private readonly LINK = 150;

  constructor(private canvas: HTMLCanvasElement) {
    this.ctx = canvas.getContext("2d")!;
    new ResizeObserver(() => this.resize()).observe(document.body);
  }

  transparent = false;

  setTheme(fx: string, bg: string, accent: string, accent2: string) {
    Object.assign(this, { fx, bg, accent, accent2 });
    this.sprite = null;
    this.seed();
    this.draw();
  }

  private resize() {
    const dpr = window.devicePixelRatio || 1;
    const w = window.innerWidth, h = window.innerHeight;
    this.canvas.width = w * dpr;
    this.canvas.height = h * dpr;
    this.canvas.style.width = w + "px";
    this.canvas.style.height = h + "px";
    this.ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.seed();
    this.draw();
  }

  private seed() {
    const w = window.innerWidth, h = window.innerHeight;
    const plexus = this.fx === "plexus";
    const n = Math.round(Math.max(plexus ? 26 : 18, Math.min(plexus ? 70 : 46, (w * h) / (plexus ? 24000 : 30000))));
    let s = 7;
    const rnd = (a: number, b: number) => { s = (s * 16807) % 2147483647; return a + ((s - 1) / 2147483646) * (b - a); };
    this.pts = [];
    for (let i = 0; i < n; i++) {
      let vx = 0, vy = 0;
      if (plexus) { const ang = rnd(0, 6.283), sp = rnd(6, 18); vx = Math.cos(ang) * sp; vy = Math.sin(ang) * sp; }
      else if (this.fx === "petals") { vx = rnd(8, 22); vy = rnd(14, 34); }
      else if (this.fx === "snow") { vx = rnd(-6, 6); vy = rnd(10, 26); }
      else { vx = rnd(-5, 5); vy = -rnd(10, 28); }      // bulles / braises : montent
      this.pts.push({ x: rnd(0, w), y: rnd(0, h), vx, vy, r: plexus ? rnd(1.3, 2.6) : rnd(0.45, 1.0),
        a: rnd(0, 6.283), spin: rnd(-1.2, 1.2) });
    }
  }

  setRunning(on: boolean) {
    on = on && this.enabled;
    if (on === this.running) return;
    this.running = on;
    if (on) { this.last = performance.now(); this.loop(); }
    else cancelAnimationFrame(this.raf);
  }

  private loop = () => {
    const now = performance.now();
    if (now - this.last >= 33) {                 // ~30 i/s suffisent pour une dérive lente
      const dt = Math.min(0.1, (now - this.last) / 1000);
      this.last = now;
      this.step(dt);
      this.draw();
    }
    if (this.running) this.raf = requestAnimationFrame(this.loop);
  };

  private step(dt: number) {
    const w = window.innerWidth, h = window.innerHeight, m = 30;
    for (const p of this.pts) {
      p.x += p.vx * dt; p.y += p.vy * dt; p.a += p.spin * dt;
      if (p.x < -m) p.x = w + m; else if (p.x > w + m) p.x = -m;
      if (p.y < -m) p.y = h + m; else if (p.y > h + m) p.y = -m;
    }
  }

  private makeSprite(): HTMLCanvasElement {
    const c = document.createElement("canvas");
    c.width = c.height = 52;
    const q = c.getContext("2d")!;
    q.scale(2, 2);
    if (this.fx === "petals") {
      const g = q.createLinearGradient(13, 3, 13, 23);
      g.addColorStop(0, this.accent2); g.addColorStop(1, this.accent);
      q.fillStyle = g;
      q.beginPath(); q.moveTo(13, 3); q.bezierCurveTo(21, 6, 22, 16, 13, 23); q.bezierCurveTo(4, 16, 5, 6, 11, 4);
      q.lineTo(13, 6.5); q.closePath(); q.fill();
    } else if (this.fx === "snow") {
      q.strokeStyle = this.accent2; q.lineWidth = 1.6; q.lineCap = "round";
      for (let k = 0; k < 3; k++) {
        q.save(); q.translate(13, 13); q.rotate((k * Math.PI) / 3);
        for (const [a, b, c2, d] of [[-8, 0, 8, 0], [5, 0, 7.5, -2.5], [5, 0, 7.5, 2.5], [-5, 0, -7.5, -2.5], [-5, 0, -7.5, 2.5]]) {
          q.beginPath(); q.moveTo(a, b); q.lineTo(c2, d); q.stroke();
        }
        q.restore();
      }
    } else if (this.fx === "bubbles") {
      q.strokeStyle = this.accent2; q.lineWidth = 1.4; q.fillStyle = this.accent + "28";
      q.beginPath(); q.arc(13, 13, 8, 0, 6.283); q.fill(); q.stroke();
      q.strokeStyle = "rgba(255,255,255,.66)"; q.beginPath(); q.arc(13, 13, 5, -2.6, -1.6); q.stroke();
    } else {
      const g = q.createRadialGradient(13, 13, 0, 13, 13, 11);
      g.addColorStop(0, "rgba(255,255,255,.9)"); g.addColorStop(0.25, this.accent2); g.addColorStop(1, this.accent + "00");
      q.fillStyle = g; q.beginPath(); q.arc(13, 13, 11, 0, 6.283); q.fill();
    }
    return c;
  }

  draw() {
    const q = this.ctx, w = window.innerWidth, h = window.innerHeight;
    if (this.transparent) { q.clearRect(0, 0, w, h); return; }   // un fond d'écran est choisi : pas de particules
    else { q.fillStyle = this.bg; q.fillRect(0, 0, w, h); }
    if (!this.transparent) for (const [cx, cy, rad, al] of [[w * 0.12, h * 0.05, w * 0.45, 0.13], [w * 0.95, h * 0.9, w * 0.4, 0.09]]) {
      const g = q.createRadialGradient(cx, cy, 0, cx, cy, rad);
      g.addColorStop(0, hexA(this.accent, al)); g.addColorStop(1, hexA(this.accent, 0));
      q.fillStyle = g; q.fillRect(0, 0, w, h);
    }
    if (!this.enabled) return;
    if (this.fx === "plexus") {
      const L = this.LINK, pts = this.pts;
      q.lineWidth = 1;
      for (let i = 0; i < pts.length; i++)
        for (let j = i + 1; j < pts.length; j++) {
          const dx = pts[j].x - pts[i].x, dy = pts[j].y - pts[i].y, d = Math.hypot(dx, dy);
          if (d < L) {
            q.strokeStyle = hexA(this.accent, 0.47 * (1 - d / L));
            q.beginPath(); q.moveTo(pts[i].x, pts[i].y); q.lineTo(pts[j].x, pts[j].y); q.stroke();
          }
        }
      for (const p of pts) {
        const g = q.createRadialGradient(p.x, p.y, 0, p.x, p.y, 11);
        g.addColorStop(0, hexA(this.accent, 0.59)); g.addColorStop(1, hexA(this.accent, 0));
        q.fillStyle = g; q.beginPath(); q.arc(p.x, p.y, 11, 0, 6.283); q.fill();
        q.fillStyle = this.accent2; q.beginPath(); q.arc(p.x, p.y, p.r, 0, 6.283); q.fill();
      }
    } else {
      this.sprite ??= this.makeSprite();
      for (const p of this.pts) {
        q.save(); q.translate(p.x, p.y); q.rotate(p.a); q.scale(p.r, p.r); q.globalAlpha = 0.55 + 0.4 * p.r;
        q.drawImage(this.sprite, -13, -13, 26, 26);
        q.restore();
      }
    }
  }
}

export function hexA(hex: string, a: number): string {
  const n = parseInt(hex.slice(1), 16);
  return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${a})`;
}
