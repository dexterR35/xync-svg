/* A headless smoke test of the window's page code (no Tauri: the Rust commands are absent, the
   pages render with no data). Starts Microsoft Edge (or Chrome) headless on the Vite dev server,
   drives it over the DevTools protocol and checks that:
   - the page renders without an uncaught error (Solid 2 halts all updates after one),
   - every sidebar button is the topmost element at its own centre (nothing covers the clicks),
   - clicking each sidebar entry shows that page.
   bun scripts/ui-smoke.ts [url]   (the dev server must run: bun run dev, port 1431) */

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const url = process.argv[2] ?? "http://localhost:1431";
const browsers = [
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
];
const exe = browsers.find((b) => existsSync(b));
if (!exe) throw new Error("no Edge or Chrome found");
const port = 9333;
const profile = mkdtempSync(join(tmpdir(), "xync-svg-ui-"));
const proc = spawn(exe, [`--headless=new`, `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, "--window-size=1280,800", "--no-first-run", "about:blank"], { stdio: "ignore" });

async function target(): Promise<string> {
  for (let i = 0; i < 50; i++) {
    try {
      const list = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()) as { type: string; webSocketDebuggerUrl: string }[];
      const page = list.find((t) => t.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    } catch {
      /* not up yet */
    }
    await Bun.sleep(200);
  }
  throw new Error("the browser did not start");
}

const ws = new WebSocket(await target());
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let id = 0;
const pending = new Map<number, (v: any) => void>();
const errors: string[] = [];
ws.addEventListener("message", (m) => {
  const msg = JSON.parse(String(m.data));
  if (msg.id && pending.has(msg.id)) {
    pending.get(msg.id)!(msg);
    pending.delete(msg.id);
  } else if (msg.method === "Runtime.exceptionThrown") {
    errors.push(msg.params.exceptionDetails?.exception?.description ?? msg.params.exceptionDetails?.text);
  } else if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") {
    errors.push(msg.params.args.map((a: any) => a.value ?? a.description ?? "").join(" "));
  }
});
const send = (method: string, params: object = {}) =>
  new Promise<any>((r) => {
    const i = ++id;
    pending.set(i, r);
    ws.send(JSON.stringify({ id: i, method, params }));
  });
const evaluate = async (expr: string) => (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result?.result?.value;

await send("Runtime.enable");
await send("Page.enable");
await send("Page.navigate", { url });
await Bun.sleep(3000);

let failed = 0;
const check = (ok: boolean, what: string) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failed++;
};

check((await evaluate("document.querySelectorAll('.nav-item').length")) === 6, "sidebar shows 6 pages");
check((await evaluate("getComputedStyle(document.documentElement).getPropertyValue('--accent-fill').trim()")) === "#8b5cf6", "the default theme uses the Xync violet");
const covered = await evaluate(`[...document.querySelectorAll('button')].filter(b => b.offsetParent).map(b => {
  const r = b.getBoundingClientRect(); const x = r.left + r.width / 2, y = r.top + r.height / 2;
  const top = document.elementFromPoint(x, y);
  return top && (top === b || b.contains(top)) ? null : (b.textContent.trim() || b.title) + ' covered by ' + (top ? top.tagName + '.' + top.className : 'nothing');
}).filter(Boolean)`);
check(Array.isArray(covered) && covered.length === 0, `every visible button receives clicks${covered?.length ? `: ${covered.join("; ")}` : ""}`);

for (const label of ["Engine", "Models", "Settings", "Logs", "About", "Trace"]) {
  await evaluate(`[...document.querySelectorAll('.nav-item')].find(b => b.textContent.includes('${label}')).click()`);
  await Bun.sleep(300);
  const h1 = await evaluate("document.querySelector('main h1')?.textContent ?? ''");
  if (label === "About") {
    const body = await evaluate("document.querySelector('main').innerText");
    check(["xync-svg", "Version", "Engine"].every((part) => body.includes(part)), "About shows the app, version and engine");
    check(!/Limn|Sift|llama\.cpp|ggml-org/i.test(body), "About shows only xync-svg branding");
  }
  check(h1 === label, `click "${label}" shows the ${label} page (h1: ${JSON.stringify(h1)})`);
}
const pressed = await evaluate(`(() => { const b = [...document.querySelectorAll('.seg button')].find(b => b.textContent === 'Photo'); b.click(); return new Promise(r => setTimeout(() => r(b.getAttribute('aria-pressed')), 200)); })()`);
check(pressed === "true", "the Photo preset button responds");
check(errors.length === 0, `no script errors${errors.length ? `: ${errors.slice(0, 3).join(" | ")}` : ""}`);

ws.close();
proc.kill();
process.exit(failed ? 1 : 0);
