import { setupWorker } from "msw/browser";
import { demoHandlers } from "./handlers";

/** The demo worker. It rejects when it cannot start, and an unhandled request is an error, never sent on. */
export const startDemoWorker = () =>
  setupWorker(...demoHandlers).start({ onUnhandledFrame: "error" });
