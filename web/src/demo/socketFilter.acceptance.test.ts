// Acceptance tests for BZ-LIVE slice 49 (AC-491): the demo socket filter lets through only same-origin Vite dev sockets.
// ASSUMED: `isViteDevSocket(url: string | URL, pageOrigin: string): boolean` is exported from `./enabled` (pure, no msw).
import { describe, expect, it, vi } from "vitest";
import { isViteDevSocket } from "./enabled";

const PAGE = "http://localhost:5173";

describe("slice 49 demo socket filter", () => {
  it.each([
    ["the Vite HMR socket", "ws://localhost:5173/?token=abc123"],
    ["the Vite HMR socket, bare root", "ws://localhost:5173/"],
    ["the Vite HMR socket as a URL object", new URL("ws://localhost:5173/?token=abc123")],
  ])("ac491 demo_socket_filter_allows_only_vite_dev: allows %s", (_n, url) => {
    expect(isViteDevSocket(url, PAGE)).toBe(true);
  });

  it("ac491 demo_socket_filter_allows_only_vite_dev: allows wss on an https page origin", () => {
    expect(isViteDevSocket("wss://localhost:5173/?token=abc", "https://localhost:5173")).toBe(true);
  });

  it.each([
    ["an /api socket on the page origin", "ws://localhost:5173/api/v1/stream"],
    ["an /api socket with a query", "ws://localhost:5173/api/v1/stream?token=abc"],
    ["an /auth socket on the page origin", "ws://localhost:5173/auth/ws"],
    ["another path on the page origin", "ws://localhost:5173/socket"],
    ["another port", "ws://localhost:8080/?token=abc"],
    ["another host", "ws://example.com/?token=abc"],
    ["another host, wss", "wss://example.com/?token=abc"],
    ["a look-alike host", "ws://localhost:5173.evil.test/?token=abc"],
    ["a host with the page origin as user info", "ws://localhost:5173@evil.test/?token=abc"],
    [
      "the loopback address on the same port (not the page origin)",
      "ws://127.0.0.1:5173/?token=abc",
    ],
    ["an http URL", "http://localhost:5173/?token=abc"],
    ["text that is not a URL", "not a url"],
    ["an empty URL", ""],
  ])("ac491 demo_socket_filter_allows_only_vite_dev: refuses %s", (_n, url) => {
    expect(isViteDevSocket(url, PAGE)).toBe(false);
  });

  it("ac491 demo_socket_filter_allows_only_vite_dev: an unusable page origin refuses everything", () => {
    expect(isViteDevSocket("ws://localhost:5173/?token=abc", "")).toBe(false);
    expect(isViteDevSocket("ws://localhost:5173/?token=abc", "null")).toBe(false);
  });

  it("ac491 demo_socket_filter_allows_only_vite_dev: the demo worker hands every unhandled frame to the predicate", async () => {
    const start = vi.fn().mockResolvedValue(undefined);
    vi.resetModules();
    vi.doMock("msw/browser", () => ({ setupWorker: () => ({ start }) }));
    const { startDemoWorker } = await import("./worker");
    await startDemoWorker();
    const options = start.mock.calls[0]![0] as { onUnhandledFrame: unknown };
    // A blanket "bypass" or "warn" would let every socket through; a blanket "error" would break Vite HMR.
    expect(typeof options.onUnhandledFrame).toBe("function");
    // msw's real callback shape: one argument with the frame and the default strategies.
    const handle = options.onUnhandledFrame as (a: {
      frame: unknown;
      defaults: { warn(): void; error(): void };
    }) => void;
    const outcome = (url: string) => {
      const print = { warn: vi.fn(), error: vi.fn() };
      let threw = false;
      try {
        handle({
          frame: { protocol: "ws", data: { connection: { url: new URL(url) } } },
          defaults: print,
        });
      } catch {
        threw = true;
      }
      return { threw, printed: print.error.mock.calls.length };
    };
    expect(outcome(`ws://${location.host}/?token=abc`)).toEqual({ threw: false, printed: 0 });
    for (const bad of [
      `ws://${location.host}/api/v1/stream`,
      `ws://${location.host}/auth/ws`,
      "ws://example.com/?token=abc",
    ]) {
      const o = outcome(bad);
      expect(o.threw || o.printed > 0, bad).toBe(true);
    }
    vi.doUnmock("msw/browser");
  });
});
