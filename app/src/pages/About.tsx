import type { JSX } from "@solidjs/web";
import { BrandMark } from "../components/Brand";
import { Group, PageHead, Setting } from "../components/ui";
import { appUpdateStatus, engine } from "../lib/store";

export default function About(): JSX.Element {
  return (
    <div class="page">
      <PageHead title="About" />
      <Group title="Application">
        <Setting
          title={<span style={{ display: "inline-flex", "align-items": "center", gap: "10px" }}>
            <BrandMark size={32} /> xync-svg
          </span>}
          desc="Convert images into editable SVG files on this computer."
        />
        <Setting title="Version" desc={appUpdateStatus()?.version ?? "…"} />
        <Setting title="Engine" desc={engine()?.active_version ?? "Choose a build on the Engine page."} />
      </Group>
    </div>
  );
}
