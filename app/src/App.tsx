import { Dynamic, type JSX } from "@solidjs/web";
import { Errored } from "solid-js";
import { Footer } from "./components/Footer";
import { Sidebar } from "./components/Sidebar";
import { page, type Page } from "./lib/store";
import About from "./pages/About";
import EnginePage from "./pages/Engine";
import Logs from "./pages/Logs";
import Models from "./pages/Models";
import SettingsPage from "./pages/Settings";
import Trace from "./pages/Trace";

/* Limn's window (docs/APP_PLAN.md, Phase 2) on Sift's layout: the sidebar, the page, the
   status footer. The work runs in the Rust core; the window shows its events.
   Each page sits in an error boundary: in Solid 2 an uncaught error halts every update of the
   window (clicks stop working), so a page that fails shows the error and Retry instead. */

const PAGES: Record<Page, () => JSX.Element> = {
  trace: Trace,
  engine: EnginePage,
  models: Models,
  settings: SettingsPage,
  logs: Logs,
  about: About,
};

export default function App(): JSX.Element {
  return (
    <div class="shell">
      <Sidebar />
      <main>
        <Errored
          fallback={(err, reset) => (
            <div class="page">
              <div class="callout error">
                <div class="what">
                  <b>This page failed.</b> {String(err())}
                </div>
                <button class="btn sm" onClick={reset}>
                  Retry
                </button>
                <button class="btn sm ghost" onClick={() => location.reload()}>
                  Reload the window
                </button>
              </div>
            </div>
          )}
        >
          <Dynamic component={PAGES[page()]} />
        </Errored>
      </main>
      <Footer />
    </div>
  );
}
