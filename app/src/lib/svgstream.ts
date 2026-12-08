/* The model's SVG, as it is written, rebuilt safely for the live drawing.

   A model's SVG is untrusted (MASTER_PLAN D10): it is never inserted as markup. This parser reads
   the streamed text incrementally (a tag stack, O(new text) per update) and rebuilds each element
   with createElementNS, keeping only the drawing vocabulary below: no scripts, no event handlers,
   no foreignObject, no <style> (CSS can load URLs), links only to '#ids' inside the document and
   url(#id) references only. The saved file is the model's own text; this is only what is shown. */

const SVG_NS = "http://www.w3.org/2000/svg";

const ELEMENTS = new Set([
  "g", "defs", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan",
  "linearGradient", "radialGradient", "stop", "clipPath", "mask", "pattern", "use", "symbol",
  "filter", "feGaussianBlur", "feOffset", "feBlend", "feColorMatrix", "feComposite", "feFlood",
  "feMerge", "feMergeNode", "feMorphology", "feTurbulence", "feDisplacementMap", "feDropShadow",
  "feComponentTransfer", "feFuncR", "feFuncG", "feFuncB", "feFuncA",
]);

/* shapes the pen draws one by one; the rest (groups, gradients, filters) just exists */
export const DRAWABLE = new Set(["path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "use"]);

const ATTRIBUTES = new Set([
  "id", "d", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "fx", "fy", "fr", "width", "height",
  "points", "transform", "viewBox", "preserveAspectRatio", "offset", "gradientUnits", "gradientTransform",
  "spreadMethod", "patternUnits", "patternContentUnits", "patternTransform", "clipPathUnits", "maskUnits",
  "maskContentUnits", "filterUnits", "primitiveUnits", "fill", "stroke", "stroke-width", "stroke-linecap",
  "stroke-linejoin", "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset", "stroke-opacity",
  "fill-opacity", "opacity", "fill-rule", "clip-rule", "stop-color", "stop-opacity", "font-family",
  "font-size", "font-weight", "font-style", "text-anchor", "dominant-baseline", "letter-spacing",
  "word-spacing", "visibility", "display", "filter", "clip-path", "mask", "stdDeviation", "in", "in2",
  "result", "mode", "values", "type", "operator", "k1", "k2", "k3", "k4", "dx", "dy", "flood-color",
  "flood-opacity", "radius", "baseFrequency", "numOctaves", "seed", "stitchTiles", "scale",
  "xChannelSelector", "yChannelSelector", "tableValues", "slope", "intercept", "amplitude", "exponent",
  "href", "xlink:href", "data-ocr", "aria-label", "paint-order", "vector-effect", "shape-rendering",
  "color-interpolation-filters", "mix-blend-mode", "isolation",
]);

function safeValue(name: string, value: string): string | null {
  const v = value.trim();
  if (/javascript:|data:(?!image\/)|expression\(/i.test(v)) return null;
  if (name === "href" || name === "xlink:href") return v.startsWith("#") ? v : null;
  if (/url\(/i.test(v)) {
    // every url(...) must point inside the document: url(#id)
    const urls = v.match(/url\([^)]*\)?/gi) ?? [];
    if (urls.some((u) => !/^url\(\s*['"]?#[-\w.:]+['"]?\s*\)$/i.test(u))) return null;
  }
  return v;
}

function decodeEntities(s: string): string {
  return s.replace(/&(#x[0-9a-f]+|#\d+|lt|gt|amp|quot|apos);/gi, (m, e: string) => {
    const k = e.toLowerCase();
    if (k === "lt") return "<";
    if (k === "gt") return ">";
    if (k === "amp") return "&";
    if (k === "quot") return '"';
    if (k === "apos") return "'";
    const code = k.startsWith("#x") ? parseInt(k.slice(2), 16) : parseInt(k.slice(1), 10);
    return Number.isFinite(code) && code > 0 && code < 0x110000 ? String.fromCodePoint(code) : m;
  });
}

const ATTR_RE = /([A-Za-z_:][-A-Za-z0-9_:.]*)\s*=\s*("([^"]*)"|'([^']*)')/g;

export interface Built {
  el: SVGElement;
  tag: string;
  /* the root's viewBox, when this is the root */
  root?: boolean;
}

export class SvgStream {
  private buf = "";
  private pos = 0;
  private stack: SVGElement[] = [];
  private skipDepth = 0; // inside an element we do not show (and its children)
  readonly svg: SVGSVGElement;
  started = false;
  viewBox: [number, number, number, number] = [0, 0, 1024, 1024];

  constructor() {
    this.svg = document.createElementNS(SVG_NS, "svg") as SVGSVGElement;
  }

  /* add newly streamed text; returns the elements created by it, in document order */
  feed(text: string): Built[] {
    this.buf += text;
    const out: Built[] = [];
    for (;;) {
      if (!this.started) {
        const i = this.buf.indexOf("<svg", this.pos);
        if (i < 0) return out;
        this.pos = i;
      }
      const lt = this.buf.indexOf("<", this.pos);
      if (lt < 0) return out;
      if (lt > this.pos) this.text(this.buf.slice(this.pos, lt));
      // comments, CDATA, declarations: skip whole
      if (this.buf.startsWith("<!--", lt)) {
        const end = this.buf.indexOf("-->", lt + 4);
        if (end < 0) { this.pos = lt; return out; }
        this.pos = end + 3;
        continue;
      }
      if (this.buf.startsWith("<![CDATA[", lt)) {
        const end = this.buf.indexOf("]]>", lt);
        if (end < 0) { this.pos = lt; return out; }
        this.pos = end + 3;
        continue;
      }
      const gt = this.findTagEnd(lt);
      if (gt < 0) { this.pos = lt; return out; }
      const raw = this.buf.slice(lt + 1, gt);
      this.pos = gt + 1;
      if (raw.startsWith("?") || raw.startsWith("!")) continue;
      if (raw.startsWith("/")) { this.close(raw.slice(1).trim()); continue; }
      const selfClosing = raw.endsWith("/");
      const body = selfClosing ? raw.slice(0, -1) : raw;
      const m = /^([A-Za-z][-A-Za-z0-9_:.]*)/.exec(body);
      if (!m) continue;
      const built = this.open(m[1], body.slice(m[1].length), selfClosing);
      if (built) out.push(built);
    }
  }

  /* the end of a tag, ignoring '>' inside quoted attribute values */
  private findTagEnd(lt: number): number {
    let quote = "";
    for (let i = lt + 1; i < this.buf.length; i++) {
      const c = this.buf[i];
      if (quote) { if (c === quote) quote = ""; }
      else if (c === '"' || c === "'") quote = c;
      else if (c === ">") return i;
    }
    return -1;
  }

  private open(tag: string, attrText: string, selfClosing: boolean): Built | null {
    if (!this.started) {
      if (tag !== "svg") return null;
      this.started = true;
      const vb = /viewBox\s*=\s*["']([^"']+)["']/.exec(attrText);
      if (vb) {
        const n = vb[1].split(/[\s,]+/).map(Number);
        if (n.length === 4 && n.every(Number.isFinite)) this.viewBox = n as [number, number, number, number];
      }
      this.svg.setAttribute("viewBox", this.viewBox.join(" "));
      this.stack = [this.svg];
      return { el: this.svg, tag: "svg", root: true };
    }
    if (this.skipDepth > 0 || !ELEMENTS.has(tag)) {
      if (!selfClosing) this.skipDepth++;
      return null;
    }
    const el = document.createElementNS(SVG_NS, tag) as SVGElement;
    ATTR_RE.lastIndex = 0;
    let a: RegExpExecArray | null;
    while ((a = ATTR_RE.exec(attrText))) {
      const name = a[1];
      if (!ATTRIBUTES.has(name)) continue;
      const value = safeValue(name, decodeEntities(a[3] ?? a[4] ?? ""));
      if (value === null) continue;
      if (name === "xlink:href") el.setAttribute("href", value);
      else el.setAttribute(name, value);
    }
    const parent = this.stack[this.stack.length - 1] ?? this.svg;
    parent.appendChild(el);
    if (!selfClosing) this.stack.push(el);
    return { el, tag };
  }

  private close(tag: string) {
    if (this.skipDepth > 0) { this.skipDepth--; return; }
    if (this.stack.length > 1 && this.stack[this.stack.length - 1].localName === tag) this.stack.pop();
    else if (tag === "svg") this.stack = [this.svg];
  }

  private text(t: string) {
    if (this.skipDepth > 0 || this.stack.length === 0) return;
    const top = this.stack[this.stack.length - 1];
    if (top.localName !== "text" && top.localName !== "tspan") return;
    if (!t.trim()) return;
    top.appendChild(document.createTextNode(decodeEntities(t)));
  }
}
