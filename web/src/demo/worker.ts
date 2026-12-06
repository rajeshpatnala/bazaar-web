import { setupWorker } from "msw/browser";
import { demoHandlers } from "./handlers";
import { activeScenario, applyScenario } from "./scenario";

/** The demo worker. It rejects when it cannot start, and an unhandled request is an error, never sent on. */
export const startDemoWorker = () =>
  setupWorker(...applyScenario(activeScenario().scenario, demoHandlers)).start({
    onUnhandledFrame: "error",
  });
