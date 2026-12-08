import type { JSX } from "@solidjs/web";
import { createSignal, For, onSettled, Show } from "solid-js";
import { Icon } from "../components/Icon";
import { Callout, PageHead, Seg } from "../components/ui";
import { commands } from "../lib/api";
import { LiveTrace } from "../lib/livetrace";
import type { PenStyle } from "../lib/pendraw";
import { attachLive, cancelTrace, chooseInput, engine, gpuPlan, input, inputError, job, onImageStart, ready, setPage, startTrace } from "../lib/store";
import "../livetrace.css";

/* The Trace page, as Baidu's demo: the image | the drawing (a pen draws each SVG element as the
   model writes it) | the SVG code. Image in, `<name>.svg` out beside it (or in a chosen folder). */

type Preset = "exact" | "drawing" | "photo";
const PRESETS: { value: Preset; label: string }[] = [
  { value: "exact", label: "Exact" },
  { value: "drawing", label: "Drawing" },
  { value: "photo", label: "Photo" },
];
const PRESET_HELP: Record<Preset, string> = {
  exact: "Deterministic tracing for diagrams, charts, logos, and CAD drawings.",
  drawing: "Temperature 0.3: a little freedom for illustrations.",
  photo: "Temperature 0.6 for natural scenes and photos.",
};

export default function Trace(): JSX.Element {
  const [preset, setPreset] = createSignal<Preset>("exact");
  const [pen, setPen] = createSignal<PenStyle>("pen");
  const [outDir, setOutDir] = createSignal<string | null>(null);
  const [now, setNow] = createSignal(performance.now());
  let drawHost: HTMLDivElement | undefined;
  let codeHost: HTMLDivElement | undefined;
  let live: LiveTrace | null = null;

  const fresh = () => {
    live?.dispose();
    if (!drawHost || !codeHost) return;
    live = new LiveTrace(drawHost, codeHost, { pen: pen() });
    attachLive(live);
  };

  onSettled(() => {
    onImageStart(() => fresh());
    const t = setInterval(() => setNow(performance.now()), 250);
    // Solid 2: onSettled returns its cleanup
    return () => {
      clearInterval(t);
      onImageStart(null);
      attachLive(null);
      live?.dispose();
    };
  });

  const running = () => !!job()?.running;
  const elapsed = () => {
    const j = job();
    return j ? ((j.finished ?? now()) - j.started) / 1000 : 0;
  };
  const last = () => {
    const o = job()?.outcomes ?? [];
    return o.length ? o[o.length - 1] : null;
  };
  const stageText = () => {
    const j = job();
    if (!j) return "";
    switch (j.stage) {
      case "starting":
        return "starting the engine";
      case "prepare":
        return "preparing the 2048 × 2048 image";
      case "read":
        return "reading the image";
      case "trace":
        return "drawing";
      case "write":
        return "writing the SVG";
      default:
        return j.cancelled ? "cancelled" : j.error ? "failed" : "done";
    }
  };

  const go = () => void startTrace(preset(), 0, outDir());

  return (
    <div class="page trace-page">
      <PageHead title="Trace" desc="Image in, editable SVG out, on this computer.">
        <Show when={!running()} fallback={
          <button class="btn danger" onClick={() => void cancelTrace()}>
            <Icon name="stop" size={14} /> Cancel
          </button>
        }>
          <button class="btn primary" disabled={!input() || !ready()} onClick={go}>
            <Icon name="play" size={14} /> Trace
          </button>
        </Show>
      </PageHead>

      <Show when={!ready()}>
        <Callout kind="warn" action={<button class="btn sm" onClick={() => setPage(engine()?.builds.some(b => b.active) ? "models" : "engine")}>Set up</button>}>
          {engine()?.builds.some(b => b.active) ? "Choose your model folder and download the recommended model on the Models page." : "Choose the recommended build on the Engine page to use hardware acceleration."}
        </Callout>
      </Show>

      <div class="trace-bar">
        <button class="btn sm" disabled={running()} onClick={async () => void chooseInput(await commands.pickImage())}>
          <Icon name="image" size={14} /> Image...
        </button>
        <button class="btn sm" disabled={running()} onClick={async () => void chooseInput(await commands.pickFolder("Choose a folder of images"))}>
          <Icon name="folder" size={14} /> Folder...
        </button>
        <span class="path grow" title={input()?.path}>
          <Show when={input()} fallback={<span class="muted">No image chosen</span>}>
            {(i) => <span>{`${i().is_folder ? `${i().images} images, first: ` : ""}${i().path}  (${i().width} x ${i().height})`}</span>}
          </Show>
        </span>
        <Seg label="Preset" value={preset()} options={PRESETS} onChange={(v) => setPreset(v)} />
        <Seg label="Drawing tool" value={pen()} options={[{ value: "pen", label: "Pen" }, { value: "cursor", label: "Pointer" }]} onChange={(v) => setPen(v as PenStyle)} />
        <button class="btn sm ghost" disabled={running()} title={outDir() ?? "The SVG is written beside the image"} onClick={async () => setOutDir(await commands.pickFolder("Write the SVGs to..."))}>
          <Icon name="download" size={14} /> {outDir() ? "Output folder set" : "Beside the image"}
        </button>
      </div>
      <div class="small muted trace-help">
        {PRESET_HELP[preset()]}
        <Show when={gpuPlan()?.plan}>{(p) => <span>{` ${gpuPlan()?.device ?? "Device"}: ${p().quant} model, ${p().kv} KV cache, up to ${p().max_new_tokens.toLocaleString()} tokens.`}</span>}</Show>
      </div>
      <Show when={inputError()}>
        <Callout kind="error">{inputError()}</Callout>
      </Show>

      <div class="trace-status">
        <Show when={job()} fallback={<span class="muted small">Choose an image, then Trace. The drawing appears as the model writes it.</span>}>
          {(j) => (
            <>
              <span class={["dot", { live: j().running, ok: !j().running && !j().error }]} />
              <span>{stageText()}</span>
              <Show when={j().total > 1}>
                <span class="muted">{`image ${j().index + 1} of ${j().total}`}</span>
              </Show>
              <span class="num">{`${j().tokens.toLocaleString()} tokens`}</span>
              <span class="num">{`${elapsed().toFixed(1)} s`}</span>
              <Show when={j().quant}>
                <span class="muted">{j().quant}</span>
              </Show>
            </>
          )}
        </Show>
      </div>

      <div class="lt-panels trace-panels">
        <div class="lt-panel">
          <span class="lt-label">Image</span>
          <Show when={input()}>{(i) => <img class="lt-image" src={i().preview} alt="the image being traced" />}</Show>
        </div>
        <div class="lt-panel">
          <span class="lt-label">Drawing</span>
          <div class="pd-host" ref={(el) => (drawHost = el)} />
        </div>
        <div class="lt-panel">
          <span class="lt-label">SVG</span>
          <div style={{ position: "absolute", inset: "0" }} ref={(el) => (codeHost = el)} />
        </div>
      </div>

      <Show when={job()?.error}>
        <Callout kind="error">{job()!.error!}</Callout>
      </Show>
      <Show when={last()}>
        {(o) => (
          <div class="trace-result">
            <Icon name={o().svg_path ? "check" : "alert"} size={16} />
            <span class="grow">
              <Show when={o().svg_path} fallback={`No SVG: ${o().error ?? "the trace did not finish"}`}>
                {`${o().svg_path} · ${o().elements} elements, ${o().texts} text labels · ${o().tokens.toLocaleString()} tokens in ${(o().seconds ?? 0).toFixed(1)} s`}
              </Show>
              <For each={o().warnings}>{(w) => <div class="small warn-text">{w}</div>}</For>
            </span>
            <Show when={o().svg_path}>
              <button class="btn sm" onClick={() => void commands.openPath(o().svg_path!)}>
                <Icon name="open" size={13} /> Open
              </button>
              <button class="btn sm" onClick={() => void commands.revealPath(o().svg_path!)}>
                <Icon name="folder" size={13} /> Show in folder
              </button>
            </Show>
            <button class="btn sm ghost" onClick={() => void commands.openPath(o().report_path)}>
              <Icon name="report" size={13} /> Report
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}
