// Acceptance tests for BZ-LIVE slice 45a: what `main.tsx` starts (AC-452, 453, 460).
// `msw/browser` is faked, so whatever file builds the demo worker gets the fake; the mock worker module is faked apart.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DISCLAIMER } from "../shared/disclaimer";
import { server } from "../mocks/server";

const BANNER =
  "DEMO DATA: invented figures. Not market data and not paper results. Nothing here reaches the app's server.";

const h = vi.hoisted(() => ({
  setupWorker: vi.fn(),
  demoStart: vi.fn(),
  mockStart: vi.fn(),
  roots: [] as unknown[],
}));
vi.mock("msw/browser", () => ({ setupWorker: h.setupWorker }));
vi.mock("../mocks/browser", () => ({ worker: { start: h.mockStart } }));
vi.mock("react-dom/client", async (importOriginal) => {
  const real = await importOriginal<typeof import("react-dom/client")>();
  const createRoot: typeof real.createRoot = (...args) => {
    const root = real.createRoot(...args);
    h.roots.push(root);
    return root;
  };
  return { ...real, createRoot, default: { ...real, createRoot } };
});

let requests: string[] = [];
const record = ({ request }: { request: Request }) => {
  requests.push(request.url);
};
const page = () => document.body.textContent ?? "";
const appRendered = () => document.querySelector(".shell") !== null; // the disclaimer is also on the start-up texts (AC-461)
const settle = () => new Promise((r) => setTimeout(r, 100)); // lets a wrong extra start or render show up

// Fresh module imports per test: leave room so a failing wait reports its own message.
vi.setConfig({ testTimeout: 15_000 });

async function boot(flags: { dev: boolean; demo?: string; mock?: string }) {
  vi.stubEnv("DEV", flags.dev);
  vi.stubEnv("VITE_DEMO", flags.demo ?? "");
  vi.stubEnv("VITE_MOCK_API", flags.mock ?? "");
  vi.resetModules();
  await import("../main");
}

beforeEach(() => {
  requests = [];
  h.roots.length = 0;
  h.setupWorker
    .mockReset()
    .mockImplementation(() => ({ start: h.demoStart, stop: vi.fn(), use: vi.fn() }));
  h.demoStart.mockReset().mockResolvedValue(undefined);
  h.mockStart.mockReset().mockResolvedValue(undefined);
  document.body.innerHTML = '<div id="root"></div>';
  window.history.pushState({}, "", "/");
  server.events.on("request:start", record);
});

afterEach(async () => {
  const { act } = await import("react");
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  act(() => (h.roots as Root[]).forEach((r) => r.unmount()));
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  server.events.removeListener("request:start", record);
  document.body.innerHTML = "";
});

describe("slice 45a start-up", () => {
  it("ac460 demo_never_starts_mock_worker: both flags start only the demo worker, which errors on unhandled", async () => {
    await boot({ dev: true, demo: "1", mock: "1" });
    await vi.waitFor(() => expect(appRendered()).toBe(true), { timeout: 5_000 });
    expect(page()).toContain(DISCLAIMER);
    await settle();
    expect(h.setupWorker).toHaveBeenCalledTimes(1);
    expect(h.setupWorker.mock.calls[0]!.length).toBeGreaterThan(0); // built with the demo handlers
    expect(h.demoStart).toHaveBeenCalledTimes(1);
    // MSW 3 name for what AC-451 calls `onUnhandledRequest: "error"`.
    expect(h.demoStart.mock.calls[0]![0]).toMatchObject({ onUnhandledFrame: expect.any(Function) }); // slice 49: only Vite's socket passes, see socketFilter tests
    expect(h.mockStart).not.toHaveBeenCalled();
    await vi.waitFor(() => expect(page()).toContain(BANNER), { timeout: 5_000 });
  });

  it("ac460 the app is not rendered and sends nothing until the demo worker has started", async () => {
    let started!: () => void;
    h.demoStart.mockImplementation(() => new Promise<void>((r) => (started = r)));
    await boot({ dev: true, demo: "1" });
    await vi.waitFor(() => expect(h.demoStart).toHaveBeenCalled(), { timeout: 5_000 });
    await settle();
    expect(appRendered()).toBe(false);
    expect(page()).toContain(DISCLAIMER); // AC-461
    expect(requests).toEqual([]);
    started();
    await vi.waitFor(() => expect(appRendered()).toBe(true), { timeout: 5_000 });
    expect(page()).toContain(DISCLAIMER);
  });

  it.each([
    [
      "the worker start rejects",
      () => void h.demoStart.mockRejectedValue(new Error("no service worker")),
    ],
    [
      "building the worker throws",
      () =>
        void h.setupWorker.mockImplementation(() => {
          throw new Error("setup failed");
        }),
    ],
  ])("ac460 demo_start_failure_renders_nothing: %s", async (_name, breakIt) => {
    breakIt();
    await boot({ dev: true, demo: "1", mock: "1" });
    await vi.waitFor(() => expect(page()).toMatch(/demo mode failed/i), { timeout: 5_000 });
    await settle();
    expect(appRendered()).toBe(false);
    expect(page()).toContain(DISCLAIMER); // AC-461
    expect(document.querySelector("nav")).toBeNull();
    expect(document.querySelector("button")).toBeNull();
    expect(requests).toEqual([]);
    expect(h.mockStart).not.toHaveBeenCalled();
  });

  it("ac460 mock_worker_needs_dev: outside DEV neither worker starts, even with both flags", async () => {
    await boot({ dev: false, demo: "1", mock: "1" });
    await vi.waitFor(() => expect(appRendered()).toBe(true), { timeout: 5_000 });
    expect(page()).toContain(DISCLAIMER);
    await settle();
    expect(h.mockStart).not.toHaveBeenCalled();
    expect(h.setupWorker).not.toHaveBeenCalled();
    expect(h.demoStart).not.toHaveBeenCalled();
    expect(page()).not.toContain(BANNER);
  });

  it("ac460 dev:mock still starts the mock worker, and only it", async () => {
    await boot({ dev: true, mock: "1" });
    await vi.waitFor(() => expect(appRendered()).toBe(true), { timeout: 5_000 });
    expect(page()).toContain(DISCLAIMER);
    await settle();
    expect(h.mockStart).toHaveBeenCalledTimes(1);
    expect(h.setupWorker).not.toHaveBeenCalled();
    expect(page()).not.toContain(BANNER);
  });

  it.each([
    ["dev without the flag", { dev: true }],
    ["dev with VITE_DEMO=true", { dev: true, demo: "true" }],
    ["a production build with VITE_DEMO=1", { dev: false, demo: "1" }],
  ])("ac452 demo_disabled_outside_dev: %s starts no demo code", async (_name, flags) => {
    await boot(flags);
    await vi.waitFor(() => expect(appRendered()).toBe(true), { timeout: 5_000 });
    expect(page()).toContain(DISCLAIMER);
    await settle();
    expect(h.setupWorker).not.toHaveBeenCalled();
    expect(h.demoStart).not.toHaveBeenCalled();
    expect(h.mockStart).not.toHaveBeenCalled();
    expect(page()).not.toContain(BANNER);
  });

  it("ac452 demo_disabled_outside_dev: main.tsx imports demo code only dynamically (the guard module aside)", () => {
    const src = readFileSync(resolve(process.cwd(), "src/main.tsx"), "utf8");
    const staticDemo = [
      ...src.matchAll(/^\s*(?:import|export)\s[^;]*?["'](\.\/demo\/[^"']+)["']/gm),
    ].map((m) => m[1]!);
    expect(staticDemo.filter((p) => !/^\.\/demo\/enabled(\.ts)?$/.test(p))).toEqual([]);
    expect(src).toMatch(/import\(\s*["']\.\/demo\//);
  });
});
