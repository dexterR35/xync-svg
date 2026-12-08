import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { cancelDownload, download } from "../lib/store";

/* One download's progress (engine build or model files), shown on the page that started it:
   the file, what is happening, a bar, Stop. Model downloads resume from where they stopped. */

const PHASE: Record<string, string> = {
  starting: "Starting",
  download: "Downloading",
  runtime: "Downloading NVIDIA's CUDA runtime",
  verify: "Checking (sha256)",
  unpack: "Unpacking",
  test: "Testing the build",
};
const gb = (b: number) => `${(b / 2 ** 30).toFixed(2)} GB`;

export function DownloadBar(props: { what: "engine" | "models" }): JSX.Element {
  const d = () => {
    const x = download();
    return x && x.what === props.what ? x : null;
  };
  const pct = () => {
    const x = d();
    return x && x.total > 0 ? Math.min(100, (x.done / x.total) * 100) : 0;
  };
  return (
    <Show when={d()}>
      {(x) => (
        <div class="setting compact download">
          <Show
            when={x().running}
            fallback={
              <span class={["small", { muted: !x().error, err: !!x().error }]}>
                {x().error ? x().error : x().cancelled ? "Stopped. Start again to resume." : "Done."}
              </span>
            }
          >
            <div class="download-row">
              <span class="small">
                {`${PHASE[x().phase] ?? x().phase}${x().file ? ` · ${x().file}` : ""}`}
                {x().total > 1 ? ` · ${gb(x().done)} of ${gb(x().total)}` : ""}
              </span>
              <button class="btn sm" onClick={() => void cancelDownload()}>
                Stop
              </button>
            </div>
            <div class="download-bar">
              <i style={{ width: `${pct()}%` }} />
            </div>
          </Show>
        </div>
      )}
    </Show>
  );
}
