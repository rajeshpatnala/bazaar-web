import { setupWorker } from "msw/browser";
import { demoHandlers } from "./handlers";

const START_TIMEOUT_MS = 10_000;

/** Resolves only when the demo worker is answering; rejects when it fails or does not start in time. */
export async function startDemoWorker(): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error("demo worker did not start in time")), START_TIMEOUT_MS);
  });
  try {
    // "error": a request with no handler is failed by the worker, never passed on (assets aside).
    await Promise.race([setupWorker(...demoHandlers).start({ onUnhandledFrame: "error" }), late]);
  } finally {
    clearTimeout(timer);
  }
}
