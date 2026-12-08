import type { JSX } from "@solidjs/web";
import { createEffect, For } from "solid-js";
import { PageHead } from "../components/ui";
import { log } from "../lib/store";

/* The session's events, readable. */

export default function Logs(): JSX.Element {
  let box: HTMLDivElement | undefined;
  createEffect(
    () => log().length,
    () => {
      if (box) box.scrollTop = box.scrollHeight;
    },
  );
  return (
    <div class="page">
      <PageHead title="Logs" desc="This session's traces and the engine's state." />
      <div class="box log-box" ref={(el) => (box = el)}>
        <For each={log()}>{(line) => <div class="log-line">{line}</div>}</For>
      </div>
    </div>
  );
}
