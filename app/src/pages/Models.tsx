import type { JSX } from "@solidjs/web";
import { createSignal, For, Show } from "solid-js";
import { DownloadBar } from "../components/DownloadBar";
import { Icon } from "../components/Icon";
import { Callout, FolderSetting, Group, PageHead, Setting } from "../components/ui";
import { commands, errText } from "../lib/api";
import { download, gpuPlan, modelsStatus, refresh, startDownload } from "../lib/store";

/* The model files (catalog/unlimited-svg-gguf.toml): the decoder in Q8_0 (8 GB GPUs) and Q4_K_M
   (6 GB), the vision projector in BF16; each pinned by size and sha256. */

const gb = (b: number) => `${(b / 2 ** 30).toFixed(2)} GB`;
const ROLE: Record<string, string> = { decoder: "Decoder", projector: "Vision projector" };

export default function Models(): JSX.Element {
  const [busy, setBusy] = createSignal(false);
  const [msg, setMsg] = createSignal("");
  const importFrom = async () => {
    const dir = await commands.pickFolder("A folder with the GGUF files");
    if (!dir) return;
    setBusy(true);
    setMsg("Copying and checking each file (sha256)...");
    try {
      await commands.modelsImport(dir);
      setMsg("Imported and checked.");
    } catch (e) {
      setMsg(errText(e));
    }
    setBusy(false);
    void refresh();
  };
  return (
    <div class="page">
      <PageHead title="Models" desc="Select and download the files needed for local tracing." />
      <Show when={modelsStatus()?.error}>
        <Callout kind="warn">{modelsStatus()!.error!}</Callout>
      </Show>
      <Group title="Folder">
        <FolderSetting kind="models" title="Models folder" desc="Where the model files go (about 5.6 GB for both sizes)." />
      </Group>
      <Group
        title="Files"
        aside={
          <span class="row" style={{ gap: "6px" }}>
            <button class="btn sm" disabled={busy() || !!download()?.running || !modelsStatus()?.folder} onClick={importFrom}>
              Import from a folder...
            </button>
            <button class="btn sm" disabled={!!download()?.running || !modelsStatus()?.folder} onClick={() => void startDownload("models", "all")}>
              Download both sizes
            </button>
            <button class="btn sm primary" disabled={!!download()?.running || !modelsStatus()?.folder} onClick={() => void startDownload("models", "auto")}>
              <Icon name="download" size={13} /> Download for this GPU
            </button>
          </span>
        }
      >
        <Setting
          title="Download"
          desc={`Each file is verified with SHA-256. "For this GPU": the vision projector and the ${(gpuPlan()?.plan.quant ?? "q8_0").toUpperCase()} decoder. A stopped download resumes.`}
        />
        <DownloadBar what="models" />
        <For each={modelsStatus()?.files ?? []}>
          {(f) => (
            <Setting title={`${ROLE[f.file.role] ?? f.file.role} · ${f.file.quant.toUpperCase()}`} desc={<span class="path">{`${f.file.name} · ${gb(f.file.size)}`}</span>}>
              <span class={["badge", { ok: f.state === "present", warn: f.state !== "present" }]}>{f.state}</span>
            </Setting>
          )}
        </For>
        <Show when={msg()}>
          <div class="setting compact">
            <span class="small muted">{msg()}</span>
          </div>
        </Show>
      </Group>
    </div>
  );
}
