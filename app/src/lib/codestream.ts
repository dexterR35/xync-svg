/* The third panel of the Trace page (as in Baidu's demo): the SVG code as it is written, coloured,
   with a caret, following the end. Complete lines are coloured once and never touched again; only
   the line being written is redrawn (plain text + caret), so a 60 KB SVG stays cheap.
   Model text only ever goes in as text nodes (textContent), never as markup. */

const TOKEN_RE = /(<\/?[A-Za-z][-\w:.]*|\/?>)|([A-Za-z_:][-\w:.]*)(?==)|("[^"]*"|'[^']*')|([^<>"'=]+|[=])/g;

function colourLine(line: string): DocumentFragment {
  const frag = document.createDocumentFragment();
  TOKEN_RE.lastIndex = 0;
  let m: RegExpExecArray | null;
  let last = 0;
  while ((m = TOKEN_RE.exec(line))) {
    if (m.index > last) frag.append(document.createTextNode(line.slice(last, m.index)));
    const span = document.createElement("span");
    span.className = m[1] ? "cs-tag" : m[2] ? "cs-attr" : m[3] ? "cs-val" : "cs-text";
    span.textContent = m[0];
    frag.append(span);
    last = TOKEN_RE.lastIndex;
    if (m[0].length === 0) TOKEN_RE.lastIndex++;
  }
  if (last < line.length) frag.append(document.createTextNode(line.slice(last)));
  return frag;
}

export class CodeStream {
  private pre: HTMLPreElement;
  private done: HTMLDivElement;
  private live: HTMLSpanElement;
  private caret: HTMLSpanElement;
  private partial = "";
  private follow = true;
  lines = 0;

  constructor(host: HTMLElement) {
    this.pre = document.createElement("pre");
    this.pre.className = "cs-pre";
    this.done = document.createElement("div");
    this.live = document.createElement("span");
    this.caret = document.createElement("span");
    this.caret.className = "cs-caret";
    this.pre.append(this.done, this.live, this.caret);
    host.replaceChildren(this.pre);
    // follow the end unless the user scrolled up to read
    this.pre.addEventListener("scroll", () => {
      this.follow = this.pre.scrollTop + this.pre.clientHeight >= this.pre.scrollHeight - 24;
    });
  }

  append(text: string) {
    const parts = (this.partial + text).split("\n");
    this.partial = parts.pop() ?? "";
    if (parts.length) {
      const frag = document.createDocumentFragment();
      for (const line of parts) {
        const row = document.createElement("div");
        row.className = "cs-line";
        row.append(colourLine(line));
        frag.append(row);
      }
      this.done.append(frag);
      this.lines += parts.length;
    }
    this.live.textContent = this.partial;
    if (this.follow) this.pre.scrollTop = this.pre.scrollHeight;
  }

  finish() {
    this.caret.remove();
  }
}
