/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// Shared by the slice 45b, 45d and 45e acceptance tests.
import { expect, vi } from "vitest";
import { server } from "../../mocks/server";

export const NOW = Date.parse("2031-03-04T05:06:07Z");
export const PHRASE = "RELEASE KILL SWITCH"; // config/risk.toml kill_switch_release_phrase

/** The only reason of a stale preview: what the delayed idea's own preview says in normal mode (AC-467). */
export const DELAYED = "Data freshness (G15): the price data is delayed.";

export type Json = Record<string, any>;

export async function call(method: "GET" | "POST", path: string, body?: unknown) {
  const res = await fetch(new URL(path, location.origin), {
    method,
    ...(method === "POST"
      ? { body: JSON.stringify(body ?? {}), headers: { "Content-Type": "application/json" } }
      : {}),
  });
  return { status: res.status, body: (await res.json()) as any };
}
export async function get(path: string): Promise<any> {
  const r = await call("GET", path);
  expect(r.status, `GET ${path}`).toBe(200);
  return r.body;
}

/** A fresh copy of the demo modules, so no state is carried over from another test. */
export async function loadDemo() {
  vi.resetModules();
  const { demoHandlers } = await import("../handlers");
  server.resetHandlers(...demoHandlers);
}
