import { waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DISCLAIMER } from "../shared/disclaimer";

const demoStart = vi.fn<(options?: unknown) => Promise<unknown>>();
const mockStart = vi.fn<() => Promise<unknown>>();
const setup = vi.fn(() => ({ start: demoStart }));

vi.mock("msw/browser", () => ({ setupWorker: () => setup() }));
vi.mock("../mocks/browser", () => ({ worker: { start: () => mockStart() } }));
vi.mock("../app/App", () => ({ App: () => <p>the app</p> }));

const root = () => document.getElementById("root")!;
const boot = () => import("../main");
const pause = () => new Promise((r) => setTimeout(r, 20));
type Flags = { DEV?: boolean; VITE_DEMO?: string; VITE_MOCK_API?: string };
const stub = (flags: Flags) => {
  for (const [key, value] of Object.entries(flags)) vi.stubEnv(key as "DEV", value as boolean);
};

beforeEach(() => {
  vi.resetModules();
  demoStart.mockReset().mockResolvedValue(undefined);
  mockStart.mockReset().mockResolvedValue(undefined);
  setup.mockClear();
  document.body.innerHTML = '<div id="root"></div>';
});
afterEach(() => {
  vi.unstubAllEnvs();
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("entry point", () => {
  it("demo_never_starts_mock_worker", async () => {
    stub({ VITE_DEMO: "1", VITE_MOCK_API: "1" });
    await boot();
    await waitFor(() => expect(root()).toHaveTextContent("the app"));
    expect(demoStart).toHaveBeenCalledExactlyOnceWith({ onUnhandledFrame: "error" });
    expect(mockStart).not.toHaveBeenCalled();
  });

  it("renders only after the demo worker is up", async () => {
    stub({ VITE_DEMO: "1" });
    let up!: () => void;
    demoStart.mockReturnValue(new Promise<void>((r) => (up = r)));
    await boot();
    await waitFor(() => expect(demoStart).toHaveBeenCalled());
    await pause();
    expect(root()).toBeEmptyDOMElement();
    up();
    await waitFor(() => expect(root()).toHaveTextContent("the app"));
  });

  it("demo_start_failure_renders_nothing", async () => {
    stub({ VITE_DEMO: "1", VITE_MOCK_API: "1" });
    demoStart.mockRejectedValue(new Error("no service worker"));
    await boot();
    await waitFor(() => expect(root()).toHaveTextContent("Demo mode failed to start."));
    await pause();
    expect(root()).not.toHaveTextContent("the app");
    expect(root()).toHaveTextContent(DISCLAIMER);
    expect(mockStart).not.toHaveBeenCalled();
  });

  it("a demo worker that never starts fails after 10 s, and a late start renders nothing", async () => {
    vi.useFakeTimers();
    stub({ VITE_DEMO: "1" });
    let up!: () => void;
    demoStart.mockReturnValue(new Promise<void>((r) => (up = r)));
    await boot();
    await vi.waitFor(() => expect(demoStart).toHaveBeenCalled());
    await vi.advanceTimersByTimeAsync(9_000);
    expect(root()).toBeEmptyDOMElement();
    await vi.advanceTimersByTimeAsync(1_100);
    expect(root()).toHaveTextContent("Demo mode failed to start.");
    up();
    await vi.advanceTimersByTimeAsync(100);
    expect(root()).not.toHaveTextContent("the app");
  });

  it("starts the mock worker, and no demo worker, with only the mock flag", async () => {
    stub({ VITE_MOCK_API: "1" });
    await boot();
    await waitFor(() => expect(root()).toHaveTextContent("the app"));
    expect(mockStart).toHaveBeenCalledOnce();
    expect(setup).not.toHaveBeenCalled();
  });

  it.each<[string, Flags]>([
    ["no flag in dev", { DEV: true }],
    ["both flags outside dev", { DEV: false, VITE_DEMO: "1", VITE_MOCK_API: "1" }],
  ])("starts no worker with %s", async (_name, flags) => {
    stub(flags);
    await boot();
    await waitFor(() => expect(root()).toHaveTextContent("the app"));
    expect(setup).not.toHaveBeenCalled();
    expect(mockStart).not.toHaveBeenCalled();
  });
});
