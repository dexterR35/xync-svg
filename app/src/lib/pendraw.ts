/* The live drawing: a pen (or a mouse pointer, as in Baidu's demo) draws each SVG element as the
   model writes it. Each shape: the pen travels to where it starts, traces its outline along the
   path (stroke-dashoffset over getTotalLength()), then the fill fades in; text is swept in.
   The pace follows the stream: a few shapes queued -> unhurried strokes; many queued (the engine
   writes 100-300 tokens a second) -> quicker strokes; far behind -> shapes appear in batches, so
   the drawing ends with the trace. Reduced motion: shapes appear as they arrive, no pen.
   The elements come from SvgStream (sanitised): nothing here parses or inserts markup. */

import { DRAWABLE, SvgStream, type Built } from "./svgstream";

type Geometry = SVGGeometryElement & { getTotalLength(): number; getPointAtLength(d: number): DOMPoint };

export type PenStyle = "pen" | "cursor";

interface Job {
  el: SVGGraphicsElement;
  tag: string;
}

const PEN_SVG = `<svg viewBox="0 0 32 32" width="34" height="34" aria-hidden="true">
  <path d="M3 29l3.2-9.6L22.4 3.2a2.3 2.3 0 0 1 3.2 0l3.2 3.2a2.3 2.3 0 0 1 0 3.2L12.6 25.8z" fill="var(--surface,#141418)" stroke="var(--pen-edge,#fff)" stroke-width="1.2" stroke-linejoin="round"/>
  <path d="M3 29l3.2-9.6 6.4 6.4z" fill="var(--accent-fill,#8b5cf6)" stroke="var(--pen-edge,#fff)" stroke-width="1"/>
  <circle cx="3.4" cy="28.6" r="1.4" fill="var(--accent-fill,#8b5cf6)"/>
</svg>`;

const CURSOR_SVG = `<svg viewBox="0 0 24 24" width="26" height="26" aria-hidden="true">
  <path d="M3 2l15 9.2-6.6 1.5 3.9 7.4-2.6 1.4-3.9-7.4L3 19z" fill="#111" stroke="#fff" stroke-width="1.4" stroke-linejoin="round"/>
</svg>`;

export class PenDrawer {
  readonly stream = new SvgStream();
  private host: HTMLElement;
  private stage: HTMLDivElement;
  private pen: HTMLDivElement;
  private queue: Job[] = [];
  private current: { job: Job; t0: number; travel: number; draw: number; from: DOMPoint; len: number; start: DOMPoint } | null = null;
  private penAt = new DOMPoint(0, 0);
  private raf = 0;
  private finished = false;
  private disposed = false;
  private reduced: boolean;
  private crop: [number, number, number, number] | null = null;
  drawn = 0;
  onProgress?: (drawn: number, total: number) => void;

  constructor(host: HTMLElement, opts: { pen?: PenStyle; reducedMotion?: boolean } = {}) {
    this.host = host;
    this.reduced = opts.reducedMotion ?? window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    this.stage = document.createElement("div");
    this.stage.className = "pd-stage";
    this.pen = document.createElement("div");
    this.pen.className = `pd-pen pd-${opts.pen ?? "pen"}`;
    this.pen.innerHTML = opts.pen === "cursor" ? CURSOR_SVG : PEN_SVG; // our own static icon, not model output
    this.pen.hidden = true;
    host.replaceChildren(this.stage, this.pen);
  }

  /* the image's box inside the model's 1024 canvas (prepared.placed / 2): show only that area */
  cropTo(x: number, y: number, w: number, h: number) {
    this.crop = [x, y, w, h];
    if (this.stream.started) this.stream.svg.setAttribute("viewBox", this.crop.join(" "));
  }

  feed(text: string) {
    if (this.disposed) return;
    for (const b of this.stream.feed(text)) this.accept(b);
    this.kick();
  }

  /* the trace ended: draw what is left quickly */
  finish() {
    this.finished = true;
    this.kick();
  }

  dispose() {
    this.disposed = true;
    cancelAnimationFrame(this.raf);
    this.queue = [];
  }

  private accept(b: Built) {
    if (b.root) {
      const svg = this.stream.svg;
      svg.setAttribute("preserveAspectRatio", "xMidYMid meet");
      svg.classList.add("pd-svg");
      if (this.crop) svg.setAttribute("viewBox", this.crop.join(" "));
      this.stage.replaceChildren(svg);
      return;
    }
    if (!DRAWABLE.has(b.tag) || b.el.closest("defs, clipPath, mask, pattern, symbol, filter")) return;
    const el = b.el as SVGGraphicsElement;
    if (this.reduced) {
      this.drawn++;
      return;
    }
    el.style.opacity = "0";
    this.queue.push({ el, tag: b.tag });
  }

  private kick() {
    if (!this.raf && !this.disposed) this.raf = requestAnimationFrame((t) => this.tick(t));
  }

  private toStage(el: SVGGraphicsElement, p: DOMPoint): DOMPoint {
    const m = el.getScreenCTM();
    const r = this.host.getBoundingClientRect();
    if (!m) return new DOMPoint(0, 0);
    const s = p.matrixTransform(m);
    return new DOMPoint(s.x - r.left, s.y - r.top);
  }

  private startPoint(el: SVGGraphicsElement): { start: DOMPoint; len: number } {
    const g = el as unknown as Geometry;
    if (typeof g.getTotalLength === "function" && el.localName !== "text") {
      try {
        const len = g.getTotalLength();
        if (len > 0 && Number.isFinite(len)) return { start: this.toStage(el, g.getPointAtLength(0)), len };
      } catch {
        /* not rendered yet: fall back to its box */
      }
    }
    try {
      const b = el.getBBox();
      return { start: this.toStage(el, new DOMPoint(b.x, b.y + b.height * 0.8)), len: 0 };
    } catch {
      return { start: this.penAt, len: 0 };
    }
  }

  private begin(job: Job, now: number) {
    const backlog = this.queue.length;
    const hurry = this.finished ? 4 : 1;
    const { start, len } = this.startPoint(job.el);
    const dist = Math.hypot(start.x - this.penAt.x, start.y - this.penAt.y);
    const pace = Math.max(0.08, 1 / (1 + backlog / 3)) / hurry;
    const travel = Math.min(220, 40 + dist * 0.6) * pace;
    const draw = (len > 0 ? Math.min(900, 160 + len * 0.9) : 260) * pace;
    const s = job.el.style;
    s.opacity = "1";
    if (len > 0) {
      const strokeAttr = job.el.getAttribute("stroke");
      const ink = strokeAttr && strokeAttr !== "none" ? strokeAttr : job.el.getAttribute("fill") || "#222";
      const scale = job.el.getScreenCTM()?.a || 1;
      s.fill = "none";
      s.stroke = ink === "none" ? "#222" : ink;
      s.strokeWidth = String(Math.max(Number(job.el.getAttribute("stroke-width")) || 0, 1.6 / scale));
      s.strokeDasharray = `${len}`;
      s.strokeDashoffset = `${len}`;
    } else {
      s.opacity = "0";
    }
    this.current = { job, t0: now, travel, draw, from: this.penAt, len, start };
  }

  private settle(job: Job, duration: number) {
    const s = job.el.style;
    for (const p of ["fill", "stroke", "stroke-width", "stroke-dasharray", "stroke-dashoffset", "opacity"]) s.removeProperty(p);
    if (duration > 30) job.el.animate([{ opacity: 0.25 }, { opacity: 1 }], { duration, easing: "ease-out" });
    this.drawn++;
  }

  private tick(now: number) {
    this.raf = 0;
    if (this.disposed) return;
    // far behind the stream: reveal the oldest shapes at once, keep the pen on the newest
    if (this.queue.length > 120) {
      for (const job of this.queue.splice(0, this.queue.length - 60)) this.settle(job, 0);
    }
    if (!this.current && this.queue.length) this.begin(this.queue.shift()!, now);
    const c = this.current;
    if (c) {
      this.pen.hidden = false;
      const t = now - c.t0;
      const ease = (x: number) => 1 - (1 - x) ** 3;
      let p: DOMPoint;
      if (t < c.travel) {
        const k = ease(t / c.travel);
        p = new DOMPoint(c.from.x + (c.start.x - c.from.x) * k, c.from.y + (c.start.y - c.from.y) * k);
      } else {
        const k = Math.min(1, (t - c.travel) / c.draw);
        const el = c.job.el;
        if (c.len > 0) {
          el.style.strokeDashoffset = `${c.len * (1 - k)}`;
          p = this.toStage(el, (el as unknown as Geometry).getPointAtLength(c.len * k));
        } else {
          el.style.opacity = `${k}`;
          let b: DOMRect | null = null;
          try { b = el.getBBox(); } catch { /* ignore */ }
          p = b ? this.toStage(el, new DOMPoint(b.x + b.width * k, b.y + b.height * 0.8)) : c.start;
        }
        if (k >= 1) {
          this.settle(c.job, c.len > 0 ? Math.min(260, c.draw * 0.8) : 0);
          this.current = null;
        }
      }
      this.penAt = p;
      this.pen.style.transform = `translate(${p.x}px, ${p.y}px)`;
      this.onProgress?.(this.drawn, this.drawn + this.queue.length + (this.current ? 1 : 0));
    } else {
      if (this.finished) this.pen.hidden = true;
      return; // idle: feed() or finish() starts the loop again
    }
    this.raf = requestAnimationFrame((t2) => this.tick(t2));
  }
}
