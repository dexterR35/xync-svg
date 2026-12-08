import { createSignal } from "solid-js";
import { commands, errText, events, inTauri, type EngineStatus, type GpuPlan, type ImageInfo, type Meters, type ModelsStatus, type Outcome, type Settings, type TraceEventPayload } from "./api";
import type { AppUpdateDone, AppUpdateProgress, InstallStatus, RestartSession, UpdateCheck, UpdateOutcome } from "./api";
import type { LiveTrace } from "./livetrace";

/* The window's state, shared by every page (Sift's pattern: module-level signals, one listener
   per event). The live drawing (lib/livetrace.ts) is not reactive: the Trace page registers its
   LiveTrace and the event listener feeds it directly, token batch by token batch. */

export type Page = "trace" | "engine" | "models" | "settings" | "logs" | "about";
export const [page, setPage] = createSignal<Page>("trace");

export const [settings, setSettings] = createSignal<Settings | null>(null);
export const [engine, setEngine] = createSignal<EngineStatus | null>(null);
export const [modelsStatus, setModelsStatus] = createSignal<ModelsStatus | null>(null);
export const [gpuPlan, setGpuPlan] = createSignal<GpuPlan | null>(null);
export const [engineState, setEngineState] = createSignal<string>("stopped");
/** the running download (engine build or model files): what, which file, its phase and bytes */
export interface Download {
  what: "engine" | "models";
  file: string;
  phase: string;
  done: number;
  total: number;
  running: boolean;
  error: string | null;
  cancelled: boolean;
}
export const [download, setDownload] = createSignal<Download | null>(null);

/** Start a download (`what`: engine, or models with a quantization: auto, q8_0, q4_k_m, all). */
export async function startDownload(what: "engine" | "models", quant = "auto") {
  setDownload({ what, file: "", phase: "starting", done: 0, total: 0, running: true, error: null, cancelled: false });
  try {
    if (what === "engine") await commands.engineInstall();
    else await commands.modelsDownload(quant);
  } catch (e) {
    setDownload((d) => (d ? { ...d, running: false, error: errText(e) } : d));
  }
}
export const cancelDownload = () => commands.downloadCancel();

/** the machine's load, a sample a second while the window shows (Sift's footer meters) */
export const [meters, setMeters] = createSignal<Meters | null>(null);

export const [input, setInput] = createSignal<ImageInfo | null>(null);
export const [inputError, setInputError] = createSignal("");

export interface Job {
  running: boolean;
  file: string;
  index: number;
  total: number;
  stage: string;
  tokens: number;
  started: number;
  firstToken: number | null;
  /** when the current image finished (the clock stops there), or null while it runs */
  finished: number | null;
  quant: string;
  note: string | null;
  outcomes: Outcome[];
  error: string | null;
  cancelled: boolean;
}
export const [job, setJob] = createSignal<Job | null>(null);
export const [log, setLog] = createSignal<string[]>([]);
const addLog = (line: string) => setLog((l) => [...l.slice(-499), `${new Date().toLocaleTimeString()}  ${line}`]);

let live: LiveTrace | null = null;
/** the Trace page's drawing (null when the page is not shown) */
export const attachLive = (t: LiveTrace | null) => {
  live = t;
};
/** called when a new image starts: the page makes a fresh LiveTrace */
let onNewImage: ((file: string) => void) | null = null;
export const onImageStart = (f: ((file: string) => void) | null) => {
  onNewImage = f;
};

export const ready = () => {
  const e = engine();
  const m = modelsStatus();
  return !!e?.builds.some((b) => b.active) && !!m && m.files.some((f) => f.file.role === "decoder" && f.state === "present") && m.files.some((f) => f.file.role === "projector" && f.state === "present");
};

export async function refresh() {
  if (!inTauri) return;
  // each on its own: one failing command must not leave the others empty
  const fail = (what: string) => (err: unknown) => {
    addLog(`${what}: ${errText(err)}`);
    return null;
  };
  void commands.appUpdateStatus().then(setAppUpdateStatus, fail("updates"));
  const [s, e, m, p] = await Promise.all([
    commands.settingsGet().catch(fail("settings")),
    commands.engineStatus().catch(fail("engine")),
    commands.modelsStatus().catch(fail("models")),
    commands.gpuPlan().catch(fail("GPU")),
  ]);
  if (s) setSettings(s);
  if (e) setEngine(e);
  if (m) setModelsStatus(m);
  if (p) setGpuPlan(p);
  if (e?.running && engineState() === "stopped") setEngineState("ready");
}

export async function saveSettings(next: Settings) {
  // another lane: the last check answered for the old one
  if (settings() && settings()!.updates.lane !== next.updates.lane) setAppUpdateCheck(null);
  setSettings(next);
  try {
    await commands.settingsSave(next);
  } catch (e) {
    addLog(`settings: ${errText(e)}`);
  }
  void refresh();
}

export async function chooseInput(path: string | null) {
  if (!path) return;
  setInputError("");
  try {
    setInput(await commands.imageInfo(path));
  } catch (e) {
    setInputError(errText(e));
  }
}

export async function startTrace(preset: string, seed: number, outDir: string | null) {
  const inp = input();
  if (!inp) return;
  const target = inp.is_folder ? inp.path.replace(/[\\/][^\\/]+$/, "") : inp.path;
  setJob({ running: true, file: "", index: 0, total: inp.images, stage: "starting", tokens: 0, started: performance.now(), firstToken: null, finished: null, quant: "", note: null, outcomes: [], error: null, cancelled: false });
  try {
    await commands.traceStart({ input: target, out_dir: outDir, preset, seed });
  } catch (e) {
    setJob((j) => (j ? { ...j, running: false, error: errText(e) } : j));
  }
}

export const cancelTrace = () => commands.traceCancel();

function onEvent(e: TraceEventPayload) {
  switch (e.type) {
    case "job_start":
      setJob((j) => (j ? { ...j, quant: `${e.quant} (${e.kv} KV)`, note: e.note } : j));
      addLog(`trace: ${e.files} image(s), ${e.quant} decoder, ${e.kv} KV cache, ${e.ctx} tokens of context`);
      if (e.note) addLog(`note: ${e.note}`);
      break;
    case "server":
      setEngineState(e.state);
      addLog(`engine ${e.state}${e.seconds != null ? ` in ${e.seconds.toFixed(1)} s` : ""}`);
      break;
    case "file_start":
      setJob((j) => (j ? { ...j, file: e.file, index: e.index, total: e.total, tokens: 0, stage: "prepare", started: performance.now(), firstToken: null, finished: null } : j));
      onNewImage?.(e.file);
      break;
    case "stage":
      setJob((j) => (j ? { ...j, stage: e.name } : j));
      break;
    case "prepared":
      live?.prepared(e.placed as [number, number, number, number]);
      break;
    case "tokens":
      live?.tokens(e.text);
      setJob((j) => (j ? { ...j, stage: "trace", tokens: e.n, firstToken: j.firstToken ?? performance.now() } : j));
      break;
    case "file_done":
      live?.finish();
      setJob((j) => (j ? { ...j, outcomes: [...j.outcomes, e.outcome], tokens: e.outcome.tokens, finished: performance.now() } : j));
      addLog(`${e.outcome.svg_path ?? "no SVG"}: ${e.outcome.tokens} tokens, ${(e.outcome.seconds ?? 0).toFixed(1)} s, ended: ${e.outcome.stop}${e.outcome.warnings.length ? ` (${e.outcome.warnings.join("; ")})` : ""}`);
      break;
    case "file_error":
      live?.finish();
      addLog(`error: ${e.file}: ${e.error}`);
      break;
    case "warning":
      addLog(`warning: ${e.message}`);
      break;
    case "job_done":
      addLog(`done: ${e.ok} of ${e.files} image(s) in ${(e.seconds ?? 0).toFixed(1)} s`);
      break;
  }
}

// ---- Limn's own updates (Sift's: signed GitHub releases, a helper copy swaps them in) ---------

export const [appUpdateStatus, setAppUpdateStatus] = createSignal<InstallStatus | null>(null);
export const [appUpdateCheck, setAppUpdateCheck] = createSignal<UpdateCheck | null>(null);
export const [appUpdateChecking, setAppUpdateChecking] = createSignal(false);
export const [appUpdateDownloading, setAppUpdateDownloading] = createSignal(false);
export const [appUpdateProgress, setAppUpdateProgress] = createSignal<AppUpdateProgress | null>(null);
export const [appUpdateError, setAppUpdateError] = createSignal<string | null>(null);
export const [appUpdateOutcome, setAppUpdateOutcome] = createSignal<UpdateOutcome | null>(null);
export const [appUpdateInstalling, setAppUpdateInstalling] = createSignal(false);
/** "Update and restart": install as soon as the download is checked */
let installAfterStage = false;

export const appUpdateAvailable = () => !!appUpdateCheck()?.update_available;
/** the version downloaded, checked and ready to install, if any */
export const appUpdateStaged = () => {
  const staged = appUpdateStatus()?.staged_version;
  if (staged) return staged;
  const c = appUpdateCheck();
  return c?.already_staged ? c.latest_version : null;
};
/** a restart waits for the trace and the downloads */
export const appUpdateBlocked = () => !!job()?.running || !!download()?.running;
export const dismissUpdateOutcome = () => setAppUpdateOutcome(null);

/** Open an https link (a release page) in the browser. */
export async function openUrl(url: string) {
  try {
    await commands.openUrl(url);
  } catch (e) {
    addLog(`open: ${errText(e)}`);
  }
}

function currentRestartSession(): RestartSession {
  const inp = input();
  return { page: page(), input: inp ? (inp.is_folder ? inp.path.replace(/[\\/][^\\/]+$/, "") : inp.path) : "" };
}

export async function checkAppUpdate(opts?: { quiet?: boolean; autoDownload?: boolean }) {
  if (appUpdateChecking()) return;
  setAppUpdateChecking(true);
  setAppUpdateError(null);
  try {
    const c = await commands.appUpdateCheck();
    setAppUpdateCheck(c);
    if (opts?.autoDownload && c.update_available && c.can_self_update && !c.already_staged && !appUpdateDownloading()) {
      void downloadAppUpdate();
    }
  } catch (e) {
    if (opts?.quiet) addLog(`update check at startup skipped: ${errText(e)}`);
    else {
      setAppUpdateError(errText(e));
      addLog(`update check: ${errText(e)}`);
    }
  }
  setAppUpdateChecking(false);
}

export async function downloadAppUpdate() {
  if (appUpdateDownloading()) return;
  setAppUpdateDownloading(true);
  setAppUpdateError(null);
  setAppUpdateProgress({ phase: "downloading", done: 0, total: appUpdateCheck()?.download_size ?? 0 });
  try {
    await commands.appUpdateDownload();
  } catch (e) {
    setAppUpdateDownloading(false);
    setAppUpdateProgress(null);
    installAfterStage = false;
    setAppUpdateError(errText(e));
    addLog(`update: ${errText(e)}`);
  }
}

export async function installAppUpdate() {
  if (appUpdateInstalling()) return;
  setAppUpdateInstalling(true);
  setAppUpdateError(null);
  try {
    await commands.appUpdateInstall(currentRestartSession());
  } catch (e) {
    setAppUpdateInstalling(false);
    setAppUpdateError(errText(e));
    addLog(`update: ${errText(e)}`);
  }
}

/** One button: install the downloaded update, or download it and then install it. */
export async function oneClickAppUpdate() {
  if (appUpdateStaged()) {
    await installAppUpdate();
    return;
  }
  installAfterStage = true;
  await downloadAppUpdate();
}

export async function rollbackAppUpdate() {
  if (appUpdateInstalling()) return;
  setAppUpdateInstalling(true);
  setAppUpdateError(null);
  try {
    await commands.appUpdateRollback(currentRestartSession());
  } catch (e) {
    setAppUpdateInstalling(false);
    setAppUpdateError(errText(e));
    addLog(`rollback: ${errText(e)}`);
  }
}

function onAppUpdateDone(e: AppUpdateDone) {
  setAppUpdateDownloading(false);
  setAppUpdateProgress(null);
  const autoInstall = installAfterStage;
  installAfterStage = false;
  if (!e.ok) {
    setAppUpdateError(e.error ?? "The update download failed.");
    addLog(`update: ${e.error ?? "the download failed"}`);
    return;
  }
  addLog(`update: xync-svg ${e.version ?? ""} downloaded, checked (SHA-256 and signature) and ready to install`);
  setAppUpdateCheck((c) => (c ? { ...c, already_staged: true } : c));
  void refresh().then(() => {
    if (autoInstall && !appUpdateBlocked()) void installAppUpdate();
  });
}

export async function start() {
  if (!inTauri) return;
  await events.appUpdateCheck.listen((ev) => setAppUpdateCheck(ev.payload));
  await events.appUpdateProgress.listen((ev) => setAppUpdateProgress(ev.payload));
  await events.appUpdateDone.listen((ev) => onAppUpdateDone(ev.payload));
  // after an update restart: how it went, and the page and image that were open
  void commands.takeUpdateOutcome().then(
    (o) => {
      if (!o) return;
      setAppUpdateOutcome(o);
      addLog(`update: ${o.message}`);
    },
    () => {},
  );
  const session = commands.takeRestartSession().catch(() => null);
  await events.traceEvent.listen((ev) => onEvent(ev.payload as unknown as TraceEventPayload));
  await events.traceDone.listen((ev) => {
    const d = ev.payload;
    setJob((j) => (j ? { ...j, running: false, error: d.error, cancelled: d.cancelled, stage: "done", finished: j.finished ?? performance.now() } : j));
    if (d.error) addLog(`error: ${d.error}`);
    void refresh();
  });
  await events.engineState.listen((ev) => setEngineState(ev.payload.state));
  await events.meters.listen((ev) => setMeters(ev.payload));
  await events.downloadProgress.listen((ev) => {
    const p = ev.payload;
    setDownload({ what: p.what as Download["what"], file: p.file, phase: p.phase, done: p.done ?? 0, total: p.total ?? 0, running: true, error: null, cancelled: false });
  });
  await events.downloadDone.listen((ev) => {
    const r = ev.payload;
    setDownload((d) => ({ ...(d ?? { what: r.what as Download["what"], file: "", phase: "", done: 0, total: 0 }), running: false, error: r.error ?? null, cancelled: r.cancelled }));
    if (r.error) addLog(`download error: ${r.error}`);
    void refresh();
  });
  await refresh();
  const sess = await session;
  if (sess) {
    const pages: Page[] = ["trace", "engine", "models", "settings", "logs", "about"];
    if (pages.includes(sess.page as Page)) setPage(sess.page as Page);
    if (sess.input) void chooseInput(sess.input);
  }
}
