import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

export default defineConfig({
  plugins: [solid()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  // WebView2 is always current on Windows 11.
  build: { target: "chrome130", sourcemap: false },
});