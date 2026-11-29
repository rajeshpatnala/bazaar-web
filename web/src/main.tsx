import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app/App";
import { startMode } from "./demo/enabled";
import { DISCLAIMER } from "./shared/disclaimer";
import "./styles.css";

async function start() {
  const root = document.getElementById("root");
  if (!root) throw new Error("missing #root");
  const mode = startMode(import.meta.env);
  // `startMode` decides. The literal DEV checks only let the production build leave both workers out.
  if (import.meta.env.DEV && mode === "demo") {
    try {
      const { startDemoWorker } = await import("./demo/worker");
      await startDemoWorker();
    } catch {
      // No app without the demo worker: nothing would answer or stop its calls.
      root.textContent = `Demo mode failed to start. The app was not opened. ${DISCLAIMER}`;
      return;
    }
  } else if (import.meta.env.DEV && mode === "mock") {
    const { worker } = await import("./mocks/browser");
    await worker.start({ onUnhandledFrame: "bypass" });
  }
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

void start();
