/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// Acceptance tests for BZ-LIVE slice 45e: the demo overview and approvals list, and the guards over the whole
// demo dataset (AC-458, 464). No blocked idea or unknown figure yet (slice 35). Everything is read through the demo handlers.
// The checkers return a list of problems, so each one is also shown failing on a broken copy (AC-464).
import { readdirSync, readFileSync } from "node:fs";
import { posix } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  allBodies,
  approvalTtlMs,
  claimProblems,
  isText,
  limitProblems,
  present,
  previewProblems,
} from "./test/checkers";
import { call, get, type Json, loadDemo, NOW } from "./test/demo";

const SYMBOLS = ["HDFCBANK", "HINDUNILVR", "INFY", "MARUTI", "RELIANCE"];

/* ---------- checkers ---------- */

type States = { ideas: Json[]; overview: Json; approvals: Json[]; alarms: Json[]; now: number };
function stateProblems({ ideas, overview, approvals, alarms, now }: States): string[] {
  const out: string[] = [];
  const symbols = [...new Set(ideas.map((i) => i.symbol as string))].sort();
  if (JSON.stringify(symbols) !== JSON.stringify(SYMBOLS)) out.push(`symbols are ${symbols}`);
  if (new Set(ideas.map((i) => i.id)).size !== ideas.length) out.push("duplicate idea id");
  if (!ideas.some((i) => !i.low_evidence && !i.data_delayed)) out.push("no allowed idea");
  if (!ideas.some((i) => i.low_evidence === true)) out.push("no low-evidence idea");
  if (!ideas.some((i) => i.data_delayed === true)) out.push("no stale-data idea");
  if (!isText(overview.capital)) out.push("overview has no capital");
  if (!/^-(?!0+\.00$)\d+\.\d{2}$/.test(String(overview.day_pnl)))
    out.push("day P&L is not negative");
  if (Object.values(overview).some((v) => !present(v) || v === ""))
    out.push("overview has an unknown figure");
  const left = approvals.map((a) => Date.parse(a.expires_at) - now);
  if (left.some((ms) => !(ms > 0))) out.push("an approval is already expired or has no time");
  if (approvals.length !== 2) out.push(`expected two approvals, got ${approvals.length}`);
  // ASSUMED: "close to expiry" is 60 s or less left; the plain pending one has at least 2 minutes.
  if (!left.some((ms) => ms > 0 && ms <= 60_000)) out.push("no approval close to expiry");
  if (!left.some((ms) => ms >= 120_000)) out.push("no plain pending approval");
  if (alarms.length !== 1) out.push(`expected one alarm, got ${alarms.length}`);
  return out;
}

const MONEY = /^-?\d+\.\d{2}$/;
const MONEY_KEYS = new Set([
  "capital",
  "day_pnl",
  "entry",
  "stop",
  "target",
  "max_loss",
  "charges",
  "total",
]);
/** The only JSON numbers a demo body may hold: counts, versions and a Problem's status. */
const COUNT_KEYS = new Set([
  "quantity",
  "qty",
  "open_positions",
  "ideas_today",
  "version",
  "status",
]);
function moneyProblems(value: unknown, path = "$", key = ""): string[] {
  if (MONEY_KEYS.has(key) && value !== null && !(typeof value === "string" && MONEY.test(value)))
    return [`${path}: money must be a 2-decimal string, got ${JSON.stringify(value)}`];
  if (typeof value === "number")
    return COUNT_KEYS.has(key) ? [] : [`${path}: a number under "${key}"`];
  if (typeof value === "string")
    return /^-?\d+(\.\d+)?$/.test(value) && !MONEY.test(value) && key !== "version"
      ? [`${path}: numeric text without 2 decimals: ${value}`]
      : [];
  if (typeof value !== "object" || value === null) return [];
  return Object.entries(value).flatMap(([k, v]) =>
    moneyProblems(v, `${path}.${k}`, Array.isArray(value) ? key : k),
  );
}

const states = (b: Record<string, any>): States => ({
  ideas: b["GET ideas"].ideas,
  overview: b["GET overview"],
  approvals: b["GET approvals"].approvals,
  alarms: b["GET alarms"],
  now: NOW,
});

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  await loadDemo();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("slice 45e demo dataset", () => {
  it("ac458 demo_dataset_covers_every_state", async () => {
    expect(stateProblems(states(await allBodies()))).toEqual([]);
  });

  it("ac458 the approvals list has the ApprovalListDto shape and the alarm the AlarmDto shape", async () => {
    const list = await get("/api/v1/approvals");
    expect(Object.keys(list)).toEqual(["approvals"]);
    expect(list.approvals).toHaveLength(2);
    for (const a of list.approvals) {
      expect(Object.keys(a).sort()).toEqual([
        "created_at",
        "expires_at",
        "id",
        "qty",
        "side",
        "symbol",
      ]);
      expect(["buy", "sell"]).toContain(a.side);
      expect(Number.isInteger(a.qty) && a.qty > 0, `qty ${a.qty}`).toBe(true);
      expect(Date.parse(a.created_at)).toBeLessThanOrEqual(NOW);
      // As the real route's ApprovalDto: a 32 hex intent id, IST times, expiry = proposed + the approval TTL.
      expect(a.id).toMatch(/^[0-9a-f]{32}$/);
      expect(a.created_at).toMatch(/\+05:30$/);
      expect(a.expires_at).toMatch(/\+05:30$/);
      expect(Date.parse(a.expires_at) - Date.parse(a.created_at)).toBe(approvalTtlMs());
    }
    expect(new Set(list.approvals.map((a: Json) => a.id)).size).toBe(list.approvals.length);
    const [alarm] = await get("/api/v1/alarms");
    expect(isText(alarm.code) && isText(alarm.message)).toBe(true);
    expect(Date.parse(alarm.since)).toBeLessThanOrEqual(NOW);
  });

  it("ac458 approval expiry follows the current time, not a fixed date", async () => {
    const left = async (now: number): Promise<number[]> => {
      vi.setSystemTime(now);
      await loadDemo();
      const { approvals } = await get("/api/v1/approvals");
      return approvals
        .map((a: Json) => Date.parse(a.expires_at) - now)
        .sort((x: number, y: number) => x - y);
    };
    const first = await left(NOW);
    const later = await left(NOW + 400 * 86_400_000);
    expect(later).toHaveLength(first.length);
    later.forEach((ms, n) => expect(Math.abs(ms - first[n]!)).toBeLessThan(1_000));
  });

  it("ac458 only times are computed: every other value is the same at another time", async () => {
    const snapshot = async (now: number) => {
      vi.setSystemTime(now);
      await loadDemo();
      return JSON.stringify(await allBodies()).replace(
        /\d{4}-\d{2}-\d{2}T[\d:.]+(Z|[+-]\d{2}:\d{2})/g,
        "<time>",
      );
    };
    const first = await snapshot(NOW);
    expect(await snapshot(NOW + 90_061_000)).toBe(first);
  });

  it("ac458 the approvals list is stamped at its first read, not when the module loads", async () => {
    vi.setSystemTime(NOW);
    await loadDemo();
    const read = NOW + 600_000; // twice the approval window after the module loaded
    vi.setSystemTime(read);
    const first = await get("/api/v1/approvals");
    const left = first.approvals
      .map((a: Json) => Date.parse(a.expires_at) - read)
      .sort((x: number, y: number) => x - y);
    expect(left).toHaveLength(2);
    expect(left[0]).toBeGreaterThan(0);
    expect(left[0]).toBeLessThanOrEqual(60_000);
    expect(left[1]).toBeGreaterThanOrEqual(120_000);
    for (const a of first.approvals) expect(Date.parse(a.created_at)).toBeLessThanOrEqual(read);
    // Kept on later reads, also once both rows are past expiry: they stay listed.
    for (const later of [read + 30_000, read + 90_000, read + 86_400_000]) {
      vi.setSystemTime(later);
      expect(await get("/api/v1/approvals"), `at +${later - read} ms`).toEqual(first);
    }
    // A reload (fresh modules) stamps them again.
    await loadDemo();
    const reloaded = await get("/api/v1/approvals");
    for (const a of reloaded.approvals)
      expect(Date.parse(a.expires_at)).toBeGreaterThan(read + 86_400_000);
  });

  it("ac458 the overview fits the UI's Overview type with every figure known", async () => {
    const body = await get("/api/v1/overview");
    expect(Object.keys(body).sort()).toEqual([
      "as_of",
      "capital",
      "data_delayed",
      "day_pnl",
      "execution_mode",
      "ideas_today",
      "open_positions",
      "regime",
    ]);
    expect(body.execution_mode).toBe("paper");
    expect(body.data_delayed).toBe(false);
    expect(Date.parse(body.as_of)).toBeLessThanOrEqual(NOW);
    expect(isText(body.regime)).toBe(true);
    for (const k of ["open_positions", "ideas_today"])
      expect(Number.isInteger(body[k]) && body[k] >= 0, k).toBe(true);
    expect(body.capital).toMatch(/^\d+\.\d{2}$/);
    expect(body.day_pnl).toMatch(/^-\d+\.\d{2}$/);
    const { overviewQuery } = await import("../features/overview/queries");
    await expect((overviewQuery.queryFn as () => Promise<unknown>)()).resolves.toEqual(
      expect.objectContaining({ capital: body.capital, day_pnl: body.day_pnl }),
    );
  });

  it("ac458 no shared account, ideas or order mock handler is served in demo mode", async () => {
    vi.resetModules();
    const { demoHandlers } = await import("./handlers");
    const { accountHandlers } = await import("../mocks/account");
    const { ideasHandlers } = await import("../mocks/ideas");
    const { ordersHandlers } = await import("../mocks/orders");
    const shared = [...accountHandlers, ...ideasHandlers, ...ordersHandlers];
    expect(demoHandlers.filter((h) => shared.includes(h))).toEqual([]);
  });

  it("ac464 the walked bodies cover every demo route", async () => {
    vi.resetModules();
    const { demoHandlers } = await import("./handlers");
    const routes = demoHandlers
      .map((h) => (h as unknown as { info: { method: unknown; path: unknown } }).info)
      .map((i) => `${String(i.method)} ${String(i.path)}`)
      .filter((r) => !/ \/(api|auth)(\/\*)?$/.test(r));
    expect(routes.sort()).toEqual(
      [
        "GET /api/v1/alarms",
        "GET /api/v1/approvals",
        "GET /api/v1/auth/me",
        "GET /api/v1/ideas",
        "GET /api/v1/killswitch",
        "GET /api/v1/overview",
        "GET /api/v1/status",
        "POST /api/v1/approvals/:id/approve",
        "POST /api/v1/ideas/:id/paper-preview",
        "POST /api/v1/killswitch/engage",
        "POST /api/v1/killswitch/release",
      ].sort(),
    );
  });

  it("ac452 the overview sample is reached only through demo/handlers.ts", () => {
    const importers = readdirSync("src", { recursive: true, encoding: "utf8" })
      .map((f) => f.replaceAll("\\", "/"))
      .filter((f) => /\.tsx?$/.test(f) && !/\.test\.|(^|\/)test\//.test(f))
      .filter((f) => !f.startsWith("demo/samples/") && f !== "demo/handlers.ts")
      .filter((f) => /["'][^"']*samples\/overview["']/.test(readFileSync(`src/${f}`, "utf8")));
    expect(importers).toEqual([]);
    expect(readFileSync("src/demo/handlers.ts", "utf8")).toMatch(/samples\/overview["']/);
  });

  it("ac458 demo_money_is_string", async () => {
    const bodies = await allBodies();
    for (const i of bodies["GET ideas"].ideas as Json[]) {
      for (const k of ["entry", "stop", "target", "max_loss"]) {
        expect(i[k], `${i.symbol}.${k}`).toEqual(expect.stringMatching(MONEY));
      }
    }
    expect(bodies["GET overview"].capital).toEqual(expect.stringMatching(MONEY));
    expect(bodies["GET overview"].day_pnl).toEqual(expect.stringMatching(MONEY));
  });

  it("ac464 demo_money_walker_covers_every_body", async () => {
    const bodies = await allBodies();
    expect(Object.keys(bodies).length).toBeGreaterThanOrEqual(16);
    for (const [name, body] of Object.entries(bodies))
      expect(moneyProblems(body), name).toEqual([]);
  });
});

/** AC-466: every row takes symbol, side and quantity from an idea whose own demo preview says `allow`. */
async function rowProblems(rows: Json[]): Promise<string[]> {
  const allowed: { idea: Json; preview: Json }[] = [];
  for (const idea of (await get("/api/v1/ideas")).ideas as Json[]) {
    const { body } = await call("POST", `/api/v1/ideas/${idea.id}/paper-preview`);
    if (body.gate?.verdict === "allow") allowed.push({ idea, preview: body });
  }
  if (allowed.length === 0) return ["no demo preview is allowed"];
  return rows.flatMap((row) => {
    const from = allowed.find(
      ({ idea }) =>
        idea.symbol === row.symbol && idea.side === row.side && idea.quantity === row.qty,
    );
    if (!from) return [`${row.symbol} ${row.side} ${row.qty}: no allowed demo idea has these`];
    if (from.idea.low_evidence || from.idea.data_delayed)
      return [`${row.symbol}: from a low-evidence or delayed idea`];
    return limitProblems(from.idea, from.preview);
  });
}

describe("slice 45e approval rows", () => {
  it("ac466 demo_approval_rows_come_from_allowed_ideas", async () => {
    const { approvals } = await get("/api/v1/approvals");
    expect(approvals).toHaveLength(2);
    expect(await rowProblems(approvals)).toEqual([]);
  });

  it("ac466 demo_approval_rows_come_from_allowed_ideas: guard proof, a bad row is reported", async () => {
    const { approvals } = await get("/api/v1/approvals");
    const { ideas } = await get("/api/v1/ideas");
    const good: Json = approvals[0];
    const refused = (ideas as Json[]).filter((i) => i.low_evidence || i.data_delayed);
    expect(refused.map((i) => i.symbol).sort()).toEqual(["HDFCBANK", "INFY"]);
    const bad: Json[] = [
      ...refused.map((i) => ({ ...good, symbol: i.symbol, side: i.side, qty: i.quantity })),
      { ...good, qty: good.qty + 1 },
      { ...good, side: good.side === "buy" ? "sell" : "buy" },
      { ...good, symbol: "OTHER" },
    ];
    for (const row of bad)
      expect(await rowProblems([row]), JSON.stringify(row)).not.toEqual([]);
  });
});

describe("slice 45b guard proof: each checker fails when its rule is broken", () => {
  it("ac464 a numeric money value is reported, top level and nested", async () => {
    const overview = structuredClone(await get("/api/v1/overview"));
    overview.capital = 100000;
    expect(moneyProblems(overview)).not.toEqual([]);
    expect(moneyProblems({ ideas: [{ entry: "2850" }] })).not.toEqual([]);
    expect(moneyProblems({ rows: [{ cash_left: 12.5 }] })).not.toEqual([]);
    expect(moneyProblems({ rows: [{ cash_left: "12.5" }] })).not.toEqual([]);
  });

  it("ac464 a preview not matching its idea is reported", async () => {
    const { ideas } = await get("/api/v1/ideas");
    const idea = (ideas as Json[])[0]!;
    const { symbol, side, entry, stop, quantity, max_loss, low_evidence } = idea;
    const order = { symbol, side, entry, stop, quantity, max_loss, charges: "1.00", total: "2.00" };
    expect(previewProblems(idea, { order, low_evidence })).toEqual([]);
    const wrong: Json = {
      symbol: "OTHER",
      side: "x",
      entry: "0.01",
      stop: "0.01",
      quantity: 0,
      max_loss: "0.01",
    };
    for (const [k, v] of Object.entries({ ...wrong, charges: 1, total: "2" })) {
      expect(previewProblems(idea, { order: { ...order, [k]: v }, low_evidence }), k).not.toEqual(
        [],
      );
    }
    expect(previewProblems(idea, { order, low_evidence: !low_evidence })).not.toEqual([]);
  });

  it("ac464 a certainty word or a results claim is reported", () => {
    for (const line of [
      "A guaranteed gain.",
      "This is a sure thing.",
      "A risk-free entry.",
      "Based on paper trading results.",
      "Backtest shows a gain.",
      "Our advice: buy.",
    ]) {
      expect(claimProblems([{ why: [line] }]), line).not.toEqual([]);
    }
  });

  it("ac464 a dropped state is reported", async () => {
    const good = states(await allBodies());
    const drops: [string, States][] = [
      ["unknown figure", { ...good, overview: { ...good.overview, capital: null } }],
      ["low evidence", { ...good, ideas: good.ideas.map((i) => ({ ...i, low_evidence: false })) }],
      ["stale", { ...good, ideas: good.ideas.map((i) => ({ ...i, data_delayed: false })) }],
      ["negative P&L", { ...good, overview: { ...good.overview, day_pnl: "350.00" } }],
      [
        "near expiry",
        {
          ...good,
          approvals: good.approvals.filter((a) => Date.parse(a.expires_at) - NOW > 60_000),
        },
      ],
      ["alarm", { ...good, alarms: [] }],
    ];
    for (const [name, broken] of drops) expect(stateProblems(broken), name).not.toEqual([]);
  });
});

describe("slice 45b demo data sources", () => {
  const dir = "src/demo/samples";
  const files = () =>
    readdirSync(dir, { recursive: true, encoding: "utf8" }).filter(
      (f) => /\.tsx?$/.test(f) && !/\.test\./.test(f),
    );
  const read = (f: string) => readFileSync(`${dir}/${f}`, "utf8");

  /** Only API types, the `web/src/mocks` fixtures and other demo modules; no way to any outside source. */
  function sourceProblems(file: string, source: string): string[] {
    const out: string[] = [];
    const imports =
      /(?:^|\n)\s*(?:import|export)\s+(type\s+)?(?:[^"';]*?\sfrom\s+)?["']([^"']+)["']|\b(?:import|require)\s*\(\s*["']([^"']+)["']/g;
    for (const m of source.matchAll(imports)) {
      const spec = (m[2] ?? m[3])!;
      const target = spec.startsWith(".") ? posix.join(dir, posix.dirname(file), spec) : spec;
      const apiType = !!m[1] && /^src\/(api\/schema|features\/[\w-]+\/types)$/.test(target);
      if (!apiType && !/^src\/(mocks|demo)\//.test(target)) out.push(`import ${spec}`);
    }
    const banned: [string, RegExp][] = [
      ["fetch", /\bfetch\b/],
      ["XMLHttpRequest", /XMLHttpRequest/],
      ["WebSocket", /WebSocket/],
      ["import.meta.glob", /import\.meta\.glob/],
      [
        "a path into data/",
        /["'`]data\/|["'`](\.{1,2}\/)+(\.\.\/)data\/|\bdata\/[\w./-]*\.(json|csv|zip|parquet|db|sqlite)\b/,
      ],
      ["an absolute URL", /(https?|wss?):\/\//i],
    ];
    return [...out, ...banned.filter(([, re]) => re.test(source)).map(([name]) => name)];
  }

  it("ac464 demo_data_has_no_outside_source", () => {
    expect(files()).toEqual(
      expect.arrayContaining(["ideas.ts", "overview.ts", "approvals.ts", "safety.ts"]),
    );
    for (const f of files()) expect(sourceProblems(f, read(f)), f).toEqual([]);
  });

  it("ac464 the source check reports each outside source", () => {
    for (const bad of [
      'import rows from "../../../../data/bars.json";',
      'import { api } from "../../api/client";',
      'import { Idea } from "../../features/ideas/types";',
      'import fs from "node:fs";',
      'const x = await import("../../api/client");',
      'fetch("/api/v1/ideas");',
      "new XMLHttpRequest();",
      'new WebSocket("/ws");',
      'import.meta.glob("./*.json");',
      'const p = "data/bhavcopy.csv";',
      'const u = "https://example.invalid/x";',
    ]) {
      expect(sourceProblems("ideas.ts", bad), bad).not.toEqual([]);
    }
    const fine =
      'import type { Idea } from "../../features/ideas/types";\nimport { ideasFixture } from "../../mocks/ideas";';
    expect(sourceProblems("ideas.ts", fine)).toEqual([]);
  });

  it('ac458 files holding money values say "invented for demo"', () => {
    const withMoney = files().filter((f) => /["']-?\d+\.\d{2}["']/.test(read(f)));
    expect(withMoney).toEqual(expect.arrayContaining(["ideas.ts", "overview.ts"]));
    for (const f of withMoney) expect(read(f), f).toMatch(/invented for demo/i);
  });
});
