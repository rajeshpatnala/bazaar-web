import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app/App";
import { startMode } from "./demo/enabled";
import { DISCLAIMER } from "./shared/disclaimer";
import "./styles.css";

/** The page while there is no app: a fixed text, with the disclaimer. */
function showNotice(root: HTMLElement, text: string) {
  const message = document.createElement("p");
  message.textContent = text;
  const disclaimer = document.createElement("footer");
  disclaimer.className = "disclaimer";
  disclaimer.textContent = DISCLAIMER;
  root.replaceChildren(message, disclaimer);
}

async function start() {
  const root = document.getElementById("root");
  if (!root) throw new Error("missing #root");
  const mode = startMode(import.meta.env);
  // `startMode` decides. The literal DEV checks only let the production build leave both workers out.
  if (import.meta.env.DEV && mode === "demo") {
    // Shown first: a start that never settles still explains itself.
    showNotice(root, "Starting demo mode...");
    try {
      const { startDemoWorker } = await import("./demo/worker");
      await startDemoWorker();
    } catch (cause) {
      console.error("Demo mode failed to start", cause);
      // No app without the demo worker: nothing would answer or stop its calls.
      showNotice(root, "Demo mode failed to start. The app was not opened.");
      return;
    }
  } else if (import.meta.env.DEV && mode === "mock") {
    const { worker } = await import("./mocks/browser");
    await worker.start({ onUnhandledFrame: "bypass" });
  }
  root.replaceChildren();
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

void start();
