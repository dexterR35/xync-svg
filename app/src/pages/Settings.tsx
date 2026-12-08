import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { Group, PageHead, Seg, Setting, Toggle } from "../components/ui";
import type { Settings } from "../lib/api";
import { gpuPlan, saveSettings, settings } from "../lib/store";

export default function SettingsPage(): JSX.Element {
  const set = (f: (c: Settings) => void) => {
    const cur = settings();
    if (!cur) return;
    const next = structuredClone(cur);
    f(next);
    void saveSettings(next);
  };
  return (
    <div class="page">
      <PageHead title="Settings" />
      <Show when={settings()}>
        {(c) => (
          <>
            <Group title="Model size">
              <Setting
                title="Decoder"
                desc={`Auto picks Q8_0 when the GPU has room (8 GB cards) and Q4_K_M otherwise (6 GB). Now: ${gpuPlan()?.plan.quant ?? "?"}.${gpuPlan()?.plan.note ? ` ${gpuPlan()!.plan.note}` : ""}`}
              >
                <Seg
                  label="Decoder"
                  value={c().trace.quant}
                  options={[
                    { value: "auto", label: "Auto" },
                    { value: "q8_0", label: "Q8_0" },
                    { value: "q4_k_m", label: "Q4_K_M" },
                  ]}
                  onChange={(v) => set((n) => (n.trace.quant = v))}
                />
              </Setting>
              <Setting title="KV cache" desc="Auto keeps it exact (f16) and uses 8 bits only when the full 30,000 tokens would not fit otherwise.">
                <Seg
                  label="KV cache"
                  value={c().engine.kv}
                  options={[
                    { value: "auto", label: "Auto" },
                    { value: "f16", label: "f16" },
                    { value: "q8_0", label: "8-bit" },
                  ]}
                  onChange={(v) => set((n) => (n.engine.kv = v))}
                />
              </Setting>
            </Group>
            <Group title="Tracing">
              <Setting title="Stop a trace stuck in a loop" desc="When the model keeps repeating the same few tokens (it can on very busy images), stop instead of running to the 30,000-token cap. Nothing written before changes.">
                <Toggle label="Loop guard" checked={c().trace.loop_guard} onChange={(v) => set((n) => (n.trace.loop_guard = v))} />
              </Setting>
              <Setting title="Keep the square canvas" desc="The model draws on a square with grey bars around the image; by default the SVG is cropped to the image (exact: no shape changes).">
                <Toggle label="Keep the square canvas" checked={c().trace.keep_canvas} onChange={(v) => set((n) => (n.trace.keep_canvas = v))} />
              </Setting>
              <Setting title="Always keep the raw text" desc="Write <name>.raw.txt next to the SVG (it is always written when the SVG is incomplete).">
                <Toggle label="Keep raw text" checked={c().trace.keep_raw} onChange={(v) => set((n) => (n.trace.keep_raw = v))} />
              </Setting>
            </Group>
            <Group title="Engine">
              <Setting title="Stop when idle" desc="Free the GPU and memory after this many minutes without a trace.">
                <Seg
                  label="Idle minutes"
                  value={String(c().engine.idle_minutes)}
                  options={["2", "5", "10", "30"].map((v) => ({ value: v, label: `${v} min` }))}
                  onChange={(v) => set((n) => (n.engine.idle_minutes = Number(v)))}
                />
              </Setting>
            </Group>
          </>
        )}
      </Show>
    </div>
  );
}
