// Slice 45e: the demo overview and approvals list (AC-458, AC-466), and the checks over every demo body and
// sample file (AC-464).
import { readdirSync, readFileSync } from "node:fs";
import { posix } from "node:path";
import { screen } from "@testing-library/react";
import { HttpHandler } from "msw";
import { afterEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";
import { applyScenario } from "./scenario";
import { allBodies, approvalTtlMs, limitProblems } from "./test/checkers";
import { call, get, type Json, loadDemo, NOW } from "./test/demo";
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
  it("demo_approval_rows_come_from_allowed_ideas", async () => {
    await loadDemo();
    const allowed: { idea: Json; preview: Json }[] = [];
    for (const idea of (await get("/api/v1/ideas")).ideas as Json[]) {
      const { body } = await call("POST", `/api/v1/ideas/${idea.id}/paper-preview`);
      if (body.gate.verdict === "allow") allowed.push({ idea, preview: body });
    }
    const rows: Json[] = (await get("/api/v1/approvals")).approvals;
    expect(rows).toHaveLength(2);
    expect(new Set(rows.map((r) => r.id)).size).toBe(2);
    for (const row of rows) {
      expect(row.id).toMatch(/^[0-9a-f]{32}$/);
      const from = allowed.find((a) => a.idea.symbol === row.symbol);
      expect(from, row.symbol).toBeDefined();
      expect(row).toMatchObject({ side: from!.idea.side, qty: from!.idea.quantity });
      expect(limitProblems(from!.idea, from!.preview)).toEqual([]);
    }
  });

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

  it("under ?demo=expire both listed rows keep their first expiry", async () => {
    freezeAt(NOW);
    server.resetHandlers(...applyScenario("expire", demoHandlers));
    const first = await get("/api/v1/approvals");
    expect(expiries(first)).toEqual([NOW + 15_000, NOW + 15_000]);
    vi.setSystemTime(NOW + 60_000);
    expect(await get("/api/v1/approvals")).toEqual(first);
  });
});

const MONEY_KEYS = ["capital", "day_pnl", "entry", "stop", "target", "max_loss", "charges", "total"];
const COUNT_KEYS = ["quantity", "qty", "open_positions", "ideas_today", "version"];

/** Money must be a 2-decimal string. Any other number must be a known count, so a new money field cannot slip by. */
function moneyProblems(v: unknown, key = "", at = "body"): string[] {
  if (MONEY_KEYS.includes(key))
    return typeof v === "string" && /^-?\d+\.\d{2}$/.test(v) ? [] : [`${at}: not money: ${String(v)}`];
  if (typeof v === "number") return COUNT_KEYS.includes(key) ? [] : [`${at}: unknown number`];
  if (typeof v !== "object" || v === null) return [];
  return Object.entries(v).flatMap(([k, x]) =>
    moneyProblems(x, Array.isArray(v) ? key : k, `${at}.${k}`),
  );
}

describe("every demo body", () => {
  it("demo_money_walker_covers_every_body", async () => {
    await loadDemo();
    const { demoHandlers: fresh } = await import("./handlers");
    const sent: Request[] = [];
    server.events.on("request:start", ({ request }) => void sent.push(request.clone()));
    const bodies = await allBodies();
    for (const [name, body] of Object.entries(bodies))
      expect(moneyProblems(body, "", name)).toEqual([]);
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

const BANNED: [string, RegExp][] = [
  ["fetch", /\bfetch\b/],
  ["XMLHttpRequest", /XMLHttpRequest/],
  ["WebSocket", /WebSocket/],
  ["import.meta.glob", /import\.meta\.glob/],
  ["data folder", /\bdata\//],
  ["absolute URL", /\b(https?|wss?):\/\/|["'`]\/\/\w/],
  ["computed import", /\b(import|require)\s*\((?!\s*["'])/],
];
const IMPORT = /(\btype\b[^;"']*?)?(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)["']([^"']+)["']/g;

/** What a sample file may not hold or import: API types by type only, mock fixtures and demo modules. */
function sourceProblems(file: string, source: string): string[] {
  const out = BANNED.filter(([, re]) => re.test(source)).map(([name]) => `${file}: ${name}`);
  for (const [, type, spec] of source.matchAll(IMPORT)) {
    const to = spec!.startsWith(".") ? posix.join(posix.dirname(file), spec!) : "";
    const apiType = /^(api\/schema|features\/\w+\/types)$/.test(to);
    if (!(/^(demo|mocks)\//.test(to) || (apiType && type))) out.push(`${file}: imports ${spec}`);
  }
  return out;
}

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
