import { setupWorker } from "msw/browser";
import { isViteDevSocket } from "./enabled";
import { demoHandlers } from "./handlers";
import { activeScenario, applyScenario } from "./scenario";

/** The demo worker. It rejects when it cannot start. An unhandled request is an error, never sent on; only Vite's own socket passes. */
export const startDemoWorker = () =>
  setupWorker(...applyScenario(activeScenario().scenario, demoHandlers)).start({
    onUnhandledFrame({ frame, defaults }) {
      // Only Vite's own dev socket passes; every other frame, socket or request, is an error.
      const url = (frame.data as { connection?: { url?: URL } } | null)?.connection?.url;
      if (frame.protocol === "ws" && url && isViteDevSocket(url, location.origin)) return;
      defaults.error();
    },
  });
