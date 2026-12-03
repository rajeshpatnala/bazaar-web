import { afterEach, expect, it, vi } from "vitest";
import { DISCLAIMER } from "../shared/disclaimer";

const h = vi.hoisted(() => ({ start: vi.fn(), createRoot: vi.fn() }));
vi.mock("./worker", () => ({ startDemoWorker: h.start }));
vi.mock("react-dom/client", () => ({ createRoot: h.createRoot }));

afterEach(() => {
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

it("demo_start_failure_logs_cause", { timeout: 15_000 }, async () => {
  const cause = new Error("no service worker");
  h.start.mockRejectedValue(cause);
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  document.body.innerHTML = '<div id="root"></div>';
  vi.stubEnv("DEV", true);
  vi.stubEnv("VITE_DEMO", "1");
  await import("../main");
  const page = () => document.body.textContent;
  await vi.waitFor(() => expect(page()).toContain("failed"), { timeout: 5_000 });
  expect(log).toHaveBeenCalledWith("Demo mode failed to start", cause);
  expect(page()).toBe(`Demo mode failed to start. The app was not opened.${DISCLAIMER}`);
  expect(h.createRoot).not.toHaveBeenCalled();
});
