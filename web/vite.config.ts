import { rmSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, loadEnv, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/** The MSW worker script is for `dev:mock` only; never ship it in the production build. */
function dropMockWorker(): Plugin {
  let outDir = "dist";
  return {
    name: "drop-mock-worker",
    apply: "build",
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir);
    },
    closeBundle() {
      rmSync(resolve(outDir, "mockServiceWorker.js"), { force: true });
    },
  };
}

const proxy = {
  "/api": { target: "http://127.0.0.1:8787", changeOrigin: true, ws: true },
  "/auth": { target: "http://127.0.0.1:8787", changeOrigin: true },
};

export default defineConfig(({ mode }) => {
  // The same sources the app's `import.meta.env` is built from: the shell's variables and the mode's env files.
  const flag = loadEnv(mode, fileURLToPath(new URL(".", import.meta.url)), "VITE_DEMO").VITE_DEMO;
  // Demo mode has no way to the app's server, also for a request the demo worker never sees.
  const demo = mode === "demo" || flag === "1";
  return {
    plugins: [react(), dropMockWorker()],
    server: { port: 5173, strictPort: true, ...(demo ? {} : { proxy }) },
  };
});
