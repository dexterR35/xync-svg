import { render } from "@solidjs/web";
import App from "./App";
import { start } from "./lib/store";
import "./styles.css";

// The window renders even when start() fails (an engine or settings problem shows on its page).
void start()
  .catch((e) => console.error("start:", e))
  .finally(() => render(() => <App />, document.getElementById("root")!));
