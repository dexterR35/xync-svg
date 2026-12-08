/* One trace on the Trace page: the pen drawing and the code panel fed from the same stream.
   `prepared` (the image's box in the 2048 square) crops the drawing to the image, as the saved
   SVG is cropped (crates/limn-core/src/svg.rs). */

import { CodeStream } from "./codestream";
import { PenDrawer, type PenStyle } from "./pendraw";

export class LiveTrace {
  readonly drawer: PenDrawer;
  readonly code: CodeStream;
  chars = 0;

  constructor(drawHost: HTMLElement, codeHost: HTMLElement, opts: { pen?: PenStyle; reducedMotion?: boolean } = {}) {
    this.drawer = new PenDrawer(drawHost, opts);
    this.code = new CodeStream(codeHost);
  }

  /* the model writes on a 1024 square = the 2048 input at half scale */
  prepared(placed: [number, number, number, number]) {
    const [x, y, w, h] = placed;
    this.drawer.cropTo(x / 2, y / 2, w / 2, h / 2);
  }

  tokens(text: string) {
    this.chars += text.length;
    this.drawer.feed(text);
    this.code.append(text);
  }

  finish() {
    this.drawer.finish();
    this.code.finish();
  }

  dispose() {
    this.drawer.dispose();
  }
}

/* Replays a finished trace at the engine's pace (Logs and the demo): `tokPerSec` ~ 4 chars a token. */
export function replay(trace: LiveTrace, text: string, tokPerSec = 260, onDone?: () => void): () => void {
  let i = 0;
  let stopped = false;
  const charsPerTick = Math.max(1, Math.round((tokPerSec * 3.6) / 30));
  const timer = setInterval(() => {
    if (stopped) return;
    const piece = text.slice(i, i + charsPerTick);
    i += charsPerTick;
    if (piece) trace.tokens(piece);
    if (i >= text.length) {
      clearInterval(timer);
      trace.finish();
      onDone?.();
    }
  }, 1000 / 30);
  return () => {
    stopped = true;
    clearInterval(timer);
  };
}
