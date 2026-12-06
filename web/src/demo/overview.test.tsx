// Slice 45e: the demo overview and approvals list (AC-458), and the checks over every demo body and
// sample file (AC-464).
import { readdirSync, readFileSync } from "node:fs";
import { screen } from "@testing-library/react";
import { HttpHandler } from "msw";
import { afterEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { allBodies, approvalTtlMs, moneyProblems, sourceProblems } from "./test/checkers";
import { get, type Json, loadDemo, NOW } from "./test/demo";
import { openDemo } from "./test/screens";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllEnvs();
  server.events.removeAllListeners();
});

const freezeAt = (now: number) => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(now);
};
const expiries = (list: Json) => (list.approvals as Json[]).map((a) => Date.parse(a.expires_at));

describe("demo overview", () => {
  it("demo_overview_has_every_figure_and_a_losing_day", async () => {
    freezeAt(NOW);
    await loadDemo();
    const o = await get("/api/v1/overview");
    expect(o).toMatchObject({ capital: "100000.00", day_pnl: "-420.00", execution_mode: "paper" });
    expect(Object.values(o).filter((v) => v === null || v === "")).toEqual([]);
    expect(o.ideas_today).toBe((await get("/api/v1/ideas")).ideas.length);
    expect(Date.parse(o.as_of)).toBe(NOW);
  });

  it("the home screen shows the demo figures", async () => {
    await openDemo("/");
    expect(await screen.findByText(/420\.00/, undefined, { timeout: 5_000 })).toBeVisible();
    expect(screen.getByText("PAPER", { selector: "h3 *" })).toBeVisible();
  });
});

describe("demo approvals list", () => {
  it("one row near expiry and one fresh, stamped at the first read and kept", async () => {
    freezeAt(NOW);
    await loadDemo();
    vi.setSystemTime(NOW + 600_000); // long after loading: nothing has been stamped yet
    const first = await get("/api/v1/approvals");
    expect(expiries(first).map((t) => t - (NOW + 600_000))).toEqual([30_000, 270_000]);
    for (const a of first.approvals)
      expect(Date.parse(a.expires_at) - Date.parse(a.created_at)).toBe(approvalTtlMs());
    vi.setSystemTime(NOW + 1_200_000);
    expect(await get("/api/v1/approvals")).toEqual(first);
  });
});

describe("every demo body", () => {
  it("demo_money_walker_covers_every_body", async () => {
    await loadDemo();
    const { demoHandlers: fresh } = await import("./handlers");
    const sent: Request[] = [];
    server.events.on("request:start", ({ request }) => void sent.push(request.clone()));
    const bodies = await allBodies();
    for (const [name, body] of Object.entries(bodies))
      expect(moneyProblems(body, name)).toEqual([]);
    // Every demo route was walked: only the four catch-all paths answer none of the requests.
    const unwalked: string[] = [];
    for (const h of fresh as HttpHandler[]) {
      if (h.info.method instanceof RegExp) continue;
      const hits = await Promise.all(sent.map((r) => h.test({ request: r.clone() })));
      if (!hits.includes(true)) unwalked.push(h.info.header);
    }
    expect(unwalked).toEqual([]);
    expect(bodies["GET overview"].day_pnl).toBe("-420.00");
  });

  it.each([
    [{ capital: 100000 }],
    [{ day_pnl: "-420" }],
    [{ order: { total: null } }],
    [{ rows: [{ margin: 12.5 }] }],
  ])("demo_money_is_string: the walker refuses %j", (bad) => {
    expect(moneyProblems(bad)).toHaveLength(1);
  });
});

describe("every demo sample file", () => {
  it("demo_data_has_no_outside_source", () => {
    const files = readdirSync("src/demo/samples", { recursive: true, encoding: "utf8" }).filter(
      (f) => /\.\w+$/.test(f),
    );
    expect(files).toEqual(expect.arrayContaining(["overview.ts", "approvals.ts", "safety.ts"]));
    for (const f of files) {
      const path = `demo/samples/${f}`;
      expect(sourceProblems(path, readFileSync(`src/${path}`, "utf8"))).toEqual([]);
    }
  });

  it.each([
    'await fetch("/x")',
    'navigator.sendBeacon("/api/x")',
    'new EventSource("/api/x")',
    "new XMLHttpRequest()",
    "new WebSocket(u)",
    'import.meta.glob("./*")',
    'const p = "../../../data/prices.csv"',
    'const u = "https://example.invalid"',
    "await import(name)",
    'import { x } from "axios";',
    'import { api } from "../../api/client";',
    'import { Overview } from "../../features/overview/types";',
  ])("the source check refuses: %s", (bad) => {
    expect(sourceProblems("demo/samples/x.ts", bad)).not.toEqual([]);
  });
});
