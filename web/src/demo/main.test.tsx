import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { DISCLAIMER } from "../shared/disclaimer";

const h = vi.hoisted(() => ({ start: vi.fn(), createRoot: vi.fn() }));
vi.mock("./worker", () => ({ startDemoWorker: h.start }));
vi.mock("react-dom/client", () => ({ createRoot: h.createRoot }));
const fetched = vi.fn();

async function boot() {
  vi.stubEnv("DEV", true);
  vi.stubEnv("VITE_DEMO", "1");
  vi.stubGlobal("fetch", fetched);
  vi.resetModules();
  await import("../main");
}
const page = () => document.body.textContent;

beforeEach(() => {
  h.createRoot.mockReset().mockReturnValue({ render: vi.fn() });
  document.body.innerHTML = '<div id="root"></div>';
});
afterEach(() => {
  vi.unstubAllEnvs();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

it("demo_start_pending_shows_starting_text", { timeout: 15_000 }, async () => {
  let started!: () => void;
  h.start.mockReset().mockReturnValue(new Promise<void>((r) => (started = r)));
  await boot();
  await vi.waitFor(() => expect(h.start).toHaveBeenCalled(), { timeout: 5_000 });
  expect(page()).toBe(`Starting demo mode...${DISCLAIMER}`);
  expect(h.createRoot).not.toHaveBeenCalled();
  expect(fetched).not.toHaveBeenCalled();
  started();
  await vi.waitFor(() => expect(h.createRoot).toHaveBeenCalled());
  expect(page()).toBe(""); // the notice is cleared for the app
});

it("demo_start_failure_logs_cause", { timeout: 15_000 }, async () => {
  const cause = new Error("no service worker");
  h.start.mockReset().mockRejectedValue(cause);
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  await boot();
  await vi.waitFor(() => expect(page()).toContain("failed"), { timeout: 5_000 });
  expect(log).toHaveBeenCalledWith("Demo mode failed to start", cause);
  expect(page()).toBe(`Demo mode failed to start. The app was not opened.${DISCLAIMER}`);
  expect(h.createRoot).not.toHaveBeenCalled();
  expect(fetched).not.toHaveBeenCalled();
});
