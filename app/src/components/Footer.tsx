import { engineLabel } from "../lib/format";
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { appUpdateAvailable, appUpdateStaged, appUpdateStatus, engine, engineState, gpuPlan, job, meters, setPage } from "../lib/store";
import { ServerDot } from "./ui";

/* The status footer: the engine (llama-server) and its build, what the next trace runs with on
   this GPU, the current trace, and the machine's load (Sift's meters: CPU, RAM, GPU, VRAM). */

const gb = (mb: number) => `${(mb / 1024).toFixed(1)} GB`;
const share = (used?: number | null, total?: number | null) => (used != null && total ? (used / total) * 100 : null);

/** One meter (Sift's): a label, a short bar (amber, then warning from 75 %, red from 90 %), the
 * percent. Props are read inside the bindings: the bar follows every sample. */
function Meter(props: { label: string; value: number; title: string }): JSX.Element {
  const pct = () => Math.max(0, Math.min(100, props.value));
  return (
    <span class="meter" title={props.title}>
      <span class="meter-label">{props.label}</span>
      <span class="meter-bar">
        <i class={{ warn: pct() >= 75 && pct() < 90, hot: pct() >= 90 }} style={{ width: `${pct()}%` }} />
      </span>
      <span class="meter-value">{Math.round(pct())}%</span>
    </span>
  );
}

function Meters(): JSX.Element {
  return (
    <Show when={meters()}>
      {(m) => (
        <span class="meters">
          <Show when={m().cpu != null}>
            <Meter label="CPU" value={m().cpu ?? 0} title={`Processor: ${Math.round(m().cpu ?? 0)}% (all cores)`} />
          </Show>
          <Show when={share(m().ram_used_mb, m().ram_total_mb) != null}>
            <Meter label="RAM" value={share(m().ram_used_mb, m().ram_total_mb) ?? 0} title={`Memory: ${gb(m().ram_used_mb ?? 0)} of ${gb(m().ram_total_mb ?? 0)}`} />
          </Show>
          <Show when={m().gpu != null}>
            <Meter label="GPU" value={m().gpu ?? 0} title={`${m().gpu_name ?? "GPU"}: ${Math.round(m().gpu ?? 0)}% busy`} />
          </Show>
          <Show when={share(m().vram_used_mb, m().vram_total_mb) != null}>
            <Meter
              label="VRAM"
              value={share(m().vram_used_mb, m().vram_total_mb) ?? 0}
              title={`Video memory: ${gb(m().vram_used_mb ?? 0)} of ${gb(m().vram_total_mb ?? 0)} (the engine loads the model here)`}
            />
          </Show>
        </span>
      )}
    </Show>
  );
}

export function Footer(): JSX.Element {
  const build = () => engine()?.builds.find((b) => b.active)?.name ?? "no engine";
  const plan = () => gpuPlan()?.plan;
  return (
    <footer class="status">
      <span class="item" title="The tracing engine starts on the first trace and stops when idle">
        <ServerDot state={engineState()} /> engine {engineState()}
      </span>
      <Show when={plan()}>
        {(p) => (
          <span class="item muted" title={p().note ?? "What the next trace runs with on this GPU"}>
            {`${p().quant} · ${p().kv} KV`}
          </span>
        )}
      </Show>
      <span class="grow">
        <Show when={job()?.running}>
          <span>{`Tracing ${(job()!.index ?? 0) + 1}/${job()!.total} · ${job()!.tokens} tokens`}</span>
        </Show>
      </span>
      <Meters />
      {/* a newer Limn (the last check), or one downloaded and ready: to Settings, App updates */}
      <Show when={appUpdateAvailable() || !!appUpdateStaged()}>
        <span class="sep">|</span>
        <button class="link" title="Settings, App updates" onClick={() => setPage("settings")}>
          {appUpdateStaged() ? "xync-svg update ready" : "xync-svg update"}
        </button>
      </Show>
      {/* short of room, these go first (styles.css): the version, then the build, then the meters */}
      <span class="sep build">|</span>
      <span class="mono build item muted">{engineLabel(build())}</span>
      <span class="sep version">|</span>
      <span class="mono version item muted">{appUpdateStatus() ? `v${appUpdateStatus()!.version}` : ""}</span>
    </footer>
  );
}
