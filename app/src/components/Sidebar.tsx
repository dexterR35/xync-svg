import type { JSX } from "@solidjs/web";
import { For, Show } from "solid-js";
import { job, page, ready, refresh, setPage, type Page } from "../lib/store";
import { BrandMark } from "./Brand";
import { Icon, type IconName } from "./Icon";

/* A compact icon rail (64 px): the mark on top, one icon with a short label per page, an accent
   edge on the current one. Engine and Models show a dot until a build and the model are in place. */

const ITEMS: { id: Page; label: string; icon: IconName }[] = [
  { id: "trace", label: "Trace", icon: "pen" },
  { id: "engine", label: "Engine", icon: "engine" },
  { id: "models", label: "Models", icon: "models" },
  { id: "settings", label: "Settings", icon: "settings" },
  { id: "logs", label: "Logs", icon: "logs" },
  { id: "about", label: "About", icon: "about" },
];

export function Sidebar(): JSX.Element {
  const go = (p: Page) => {
    setPage(p);
    void refresh();
  };
  return (
    <aside class="sidebar">
      <div class="brand" title="xync-svg">
        <BrandMark size={34} title="xync-svg" />
      </div>
      <nav aria-label="Pages">
        <For each={ITEMS}>
          {(item) => (
            <button class="nav-item" aria-current={page() === item.id ? "page" : undefined} title={item.label} onClick={() => go(item.id)}>
              <Icon name={item.icon} size={20} />
              <span class="label">{item.label}</span>
              <Show when={item.id === "trace" && job()?.running}>
                <span class="pip live" title="Tracing" />
              </Show>
              <Show when={(item.id === "engine" || item.id === "models") && !ready()}>
                <span class="pip" title="Not set up yet" />
              </Show>
            </button>
          )}
        </For>
      </nav>
    </aside>
  );
}
