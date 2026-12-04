// Acceptance tests for BZ-LIVE slice 45e: a stale preview is never approvable and an expiry never slides (AC-467).
import { http, HttpResponse, type RequestHandler } from "msw";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import type { Scenario } from "./scenario";
import { call, DELAYED, get, type Json, NOW } from "./test/demo";

const BLOCKED = { verdict: "block", reasons: [DELAYED] };
const IDS = ["demo-reliance", "demo-hdfcbank", "demo-infy", "demo-hindunilvr", "demo-maruti"];

/** Fresh modules, as after a page reload; `extra` handlers go ahead of the demo list. */
async function load(scenario: Scenario, extra: RequestHandler[] = []) {
  vi.resetModules();
  const { demoHandlers } = await import("./handlers");
  const { applyScenario } = await import("./scenario");
  const list = [...extra, ...demoHandlers];
  const show = (s: Scenario) => server.resetHandlers(...applyScenario(s, list));
  show(scenario);
  return { show, plain: () => server.resetHandlers(...list) };
}

const preview = async (id: string): Promise<Json> =>
  (await call("POST", `/api/v1/ideas/${id}/paper-preview`)).body;
const rows = async (): Promise<Json[]> => (await get("/api/v1/approvals")).approvals;
const expiries = async () => (await rows()).map((r) => Date.parse(r.expires_at));
const without = (v: Json, ...keys: string[]) =>
  Object.fromEntries(Object.entries(v).filter(([k]) => !keys.includes(k)));

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("slice 45e stale scenario", () => {
  it("ac467 demo_stale_preview_is_blocked: every demo preview, with only the delayed reason", async () => {
    const { show, plain } = await load("stale");
    plain();
    const before = new Map<string, Json>();
    for (const id of IDS) before.set(id, await preview(id));
    // Without the rewrite there is an approvable preview, so the block below is the scenario's doing.
    expect(before.get("demo-reliance")!.gate.verdict).toBe("allow");
    // Exactly the reason the delayed idea's own preview (HDFCBANK) carries in normal mode.
    show("normal");
    expect((await preview("demo-hdfcbank")).gate.reasons).toEqual([DELAYED]);
    show("stale");
    for (const id of IDS) {
      const body = await preview(id);
      expect(body.gate, id).toEqual(BLOCKED);
      expect(without(body, "gate", "as_of", "expires_at"), id).toEqual(
        without(before.get(id)!, "gate", "as_of", "expires_at"),
      );
    }
    // Only the answer is rewritten: the samples keep their own gates.
    plain();
    for (const id of IDS) expect((await preview(id)).gate, id).toEqual(before.get(id)!.gate);
  });

  it("ac467 demo_stale_preview_is_blocked: a preview served by a later handler is blocked too", async () => {
    await load("stale", [
      http.post("/api/v1/ideas/later/paper-preview", () =>
        HttpResponse.json({ gate: { verdict: "allow", reasons: ["a", "b"] } }),
      ),
    ]);
    expect(await preview("later")).toEqual({ gate: BLOCKED });
  });

  it("ac467 demo_stale_preview_is_blocked: an unknown idea stays a 404 with no gate", async () => {
    await load("stale");
    const r = await call("POST", "/api/v1/ideas/nope/paper-preview");
    expect(r.status).toBe(404);
    expect(r.body.code).toBe("not_found");
    expect(r.body).not.toHaveProperty("gate");
  });

  it.each(["normal", "slow", "expire"] as const)(
    "ac467 the low-evidence and delayed previews stay blocked in %s",
    async (s) => {
      await load(s);
      for (const id of ["demo-infy", "demo-hdfcbank"])
        expect((await preview(id)).gate.verdict, id).toBe("block");
    },
    20_000,
  );
});

describe("slice 45e expire scenario", () => {
  it("ac467 demo_expire_does_not_slide: each preview gets its own 15 s, each listed row keeps its first", async () => {
    await load("expire");
    const first = await rows();
    expect(first).toHaveLength(2);
    for (const r of first) expect(Date.parse(r.expires_at), r.id).toBe(NOW + 15_000);
    for (const [n, id] of IDS.entries()) {
      const at = NOW + (n + 1) * 4_000;
      vi.setSystemTime(at);
      expect(Date.parse((await preview(id)).expires_at), id).toBe(at + 15_000);
      expect(await rows(), `after ${id}`).toEqual(first);
    }
    // A re-read list has run out.
    vi.setSystemTime(NOW + 3_600_000);
    expect(await rows()).toEqual(first);
  });

  it("ac467 demo_expire_does_not_slide: the stamp is per row id, from the first answer that carries it", async () => {
    const row = (id: string, expires_at = "2031-01-01T10:00:00+05:30") => ({ id, expires_at });
    let listed = [row("a")];
    await load("expire", [
      http.get("/api/v1/approvals", () => HttpResponse.json({ approvals: listed })),
    ]);
    expect(await expiries()).toEqual([NOW + 15_000]);
    vi.setSystemTime(NOW + 60_000);
    listed = [row("b"), row("a", "2032-01-01T10:00:00+05:30")];
    expect(await expiries()).toEqual([NOW + 75_000, NOW + 15_000]);
    // A row that leaves the list and comes back is not given a new window.
    listed = [];
    expect(await expiries()).toEqual([]);
    vi.setSystemTime(NOW + 120_000);
    listed = [row("a"), row("b")];
    expect(await expiries()).toEqual([NOW + 15_000, NOW + 75_000]);
  });

  it("ac467 demo_expire_does_not_slide: kept in module memory only, so a reload resets it", async () => {
    const stored = vi.spyOn(Storage.prototype, "setItem");
    const open = vi.fn();
    vi.stubGlobal("indexedDB", { open });
    const cookie = document.cookie;
    const { plain } = await load("expire");
    const own = await expiries();
    expect(own).toEqual([NOW + 15_000, NOW + 15_000]);
    vi.setSystemTime(NOW + 60_000);
    // The sample rows themselves are not edited.
    plain();
    for (const e of await expiries()) expect(e).not.toBe(NOW + 15_000);
    await load("expire");
    expect(await expiries()).toEqual([NOW + 75_000, NOW + 75_000]);
    expect(stored).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
    expect(document.cookie).toBe(cookie);
  });
});
