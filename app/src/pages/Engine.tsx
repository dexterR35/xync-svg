import { engineLabel } from "../lib/format";
import type { JSX } from "@solidjs/web";
import { createSignal, For, onSettled, Show } from "solid-js";
import { DownloadBar } from "../components/DownloadBar";
import { Icon } from "../components/Icon";
import { Callout, FolderSetting, Group, PageHead, Setting } from "../components/ui";
import { commands, errText, type EngineRelease } from "../lib/api";
import { download, engine, engineState, gpuPlan, job, refresh, startDownload } from "../lib/store";

/* The engine: llama.cpp builds in the user's engine folder (Sift's Engine page). Until official
   llama.cpp has the faithful 2048 view (ggml-org/llama.cpp#33456), the build is our fork's,
   added from its bin folder; then official builds, downloaded and verified as Sift does. */

const gb = (b: number) => `${(b / 2 ** 30).toFixed(2)} GB`;

export default function EnginePage(): JSX.Element {
  const [msg, setMsg] = createSignal("");
  const [latest, setLatest] = createSignal<EngineRelease | null>(null);
  const [latestErr, setLatestErr] = createSignal("");
  const check = async () => {
    setLatestErr("");
    try {
      setLatest(await commands.engineLatest());
    } catch (e) {
      setLatest(null);
      setLatestErr(errText(e));
    }
  };
  onSettled(() => void check());
  const installed = () => !!latest() && !!engine()?.builds.some((b) => b.active && b.name === latest()!.build_name);
  const busy = () => !!download()?.running || !!job()?.running;
  const add = async () => {
    const dir = await commands.pickFolder("Choose an engine folder containing llama-server");
    if (!dir) return;
    try {
      setMsg(`Added ${engineLabel(await commands.engineAdd(dir))} and made it active.`);
    } catch (e) {
      setMsg(errText(e));
    }
    void refresh();
  };
  const use = async (name: string) => {
    try {
      await commands.engineUse(name);
    } catch (e) {
      setMsg(errText(e));
    }
    void refresh();
  };
  return (
    <div class="page">
      <PageHead title="Engine" desc="Run the tracing model on this computer." />
      <Show when={engine()?.error}>
        <Callout kind="warn">{engine()!.error!}</Callout>
      </Show>
      <Group title="Hardware">
        <Setting title={gpuPlan()?.device ?? "Checking this computerâ€¦"} desc={gpuPlan()?.has_gpu === false ? "The CPU engine is bundled with xync-svg. Choose your files on the Models page to start tracing." : "The engine build and model are selected for this device."} />
      </Group>
      <Show when={gpuPlan()?.has_gpu !== false}>
        <Group title="Folder">
          <FolderSetting kind="engine" title="Engine folder" desc="Where downloaded engine builds are stored." />
        </Group>
        <Group
          title="Download"
          aside={
            <button class="btn sm" disabled={busy()} onClick={() => void check()}>
              Check again
            </button>
          }
        >
          <Show when={latest()} fallback={<Setting title="Newest build" desc={latestErr() || "Checking available buildsâ€¦"} />}>
            {(r) => (
              <Setting
                title={`Newest for this computer: ${engineLabel(r().build_name)}`}
                desc={`For ${r().label} Â· ${gb(r().size ?? 0)} with ${r().runtime_url ? "NVIDIA's CUDA runtime" : "nothing else"} Â· checked by sha256`}
              >
                <Show when={!installed()} fallback={<span class="badge ok">installed</span>}>
                  <button class="btn sm primary" disabled={busy() || !engine()?.folder} onClick={() => void startDownload("engine")}>
                    <Icon name="download" size={13} /> Download and use
                  </button>
                </Show>
              </Setting>
            )}
          </Show>
          <DownloadBar what="engine" />
        </Group>
      </Show>
      <Group
        title="Builds"
        aside={
          <button class="btn sm" disabled={!engine()?.folder || gpuPlan()?.has_gpu === false} onClick={add}>
            <Icon name="plus" size={13} /> Add a build folder...
          </button>
        }
      >
        <Show when={(engine()?.builds.length ?? 0) > 0} fallback={<Setting title="No build yet" desc="Download a compatible engine or choose its folder." />}>
          <For each={engine()!.builds}>
            {(b) => (
              <Setting title={engineLabel(b.name)} desc={`${gb(b.bytes)}${b.active && engine()?.active_version ? ` Â· ${engine()!.active_version}` : ""}`}>
                <Show
                  when={b.active}
                  fallback={
                    <button class="btn sm" disabled={!!job()?.running} onClick={() => void use(b.name)}>
                      Use
                    </button>
                  }
                >
                  <span class="badge">active</span>
                </Show>
              </Setting>
            )}
          </For>
        </Show>
        <Show when={msg()}>
          <div class="setting compact">
            <span class="small muted">{msg()}</span>
          </div>
        </Show>
      </Group>
      <Group title="Running">
        <Setting title={`Engine Â· ${engineState()}`} desc="Started by the first trace, kept warm between traces, stopped when idle (Settings) and with the app.">
          <button
            class="btn sm"
            disabled={engineState() === "stopped" || !!job()?.running}
            onClick={async () => {
              await commands.engineStop();
              void refresh();
            }}
          >
            <Icon name="stop" size={13} /> Stop now
          </button>
        </Setting>
      </Group>
    </div>
  );
}
