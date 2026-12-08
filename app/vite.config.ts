import { defineConfig } from "vite";
import solid from "@solidjs/vite-plugin";

export default defineConfig({
  plugins: [...solid()],
  clearScreen: false,
  server: { port: 1431, strictPort: true },
});
