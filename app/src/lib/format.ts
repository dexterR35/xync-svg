/** Display helpers: sizes, durations, paths (Windows or forward slashes). */

export const gb = (b: number) => `${(b / 1e9).toFixed(b >= 1e10 ? 1 : 2)} GB`;
export const mb = (b: number) => `${Math.round(b / 1e6)} MB`;
export const size = (b: number) => (b >= 1e9 ? gb(b) : b >= 1e6 ? mb(b) : `${Math.max(1, Math.round(b / 1e3))} KB`);

export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

export const seconds = (s: number) => (s >= 90 ? clock(s * 1000) : `${s.toFixed(1)} s`);

export function fileName(p: string): string {
  const parts = p.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? p;
}

export function dirName(p: string): string {
  const i = Math.max(p.lastIndexOf("\\"), p.lastIndexOf("/"));
  if (i < 0) return "";
  if (i === 0) return p.slice(0, 1);
  // Keep Windows drive root trailing separator (e.g. "C:\foo.pdf" -> "C:\")
  if (i === 2 && /^[A-Za-z]:/.test(p)) return p.slice(0, 3);
  return p.slice(0, i);
}

/** Join `dir` and `name` using the directory's path separator without doubling it. */
export function joinPath(dir: string, name: string): string {
  const sep = dir.includes("/") && !dir.includes("\\") ? "/" : "\\";
  return `${dir.replace(/[\\/]+$/, "")}${sep}${name}`;
}

export function stem(p: string): string {
  const n = fileName(p);
  const i = n.lastIndexOf(".");
  return i > 0 ? n.slice(0, i) : n;
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** Preserve the on-disk ID and display backend and build information to the user. */
export function engineLabel(id: string): string {
  const match = /^limn-engine-([0-9a-f]+)-(metal|cuda-([\d.]+)-(.+))$/i.exec(id);
  if (!match) return id;
  const backend = match[2] === "metal" ? "Metal" : "CUDA " + match[3] + " · " + match[4];
  return backend + " (" + match[1] + ")";
}
