// Slice 45b: what the demo dataset holds (AC-458, 459, 462, 464).
import { readdirSync, readFileSync } from "node:fs";
import { beforeEach, expect, it } from "vitest";
import type { components } from "../api/schema";
import type { IdeasResponse } from "../features/ideas/types";
import type { PaperPreview } from "../features/orders/types";
import type { Overview } from "../features/overview/types";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";

type S = components["schemas"];

beforeEach(() => server.resetHandlers(...demoHandlers));

const send = (path: string, body?: string) =>
  fetch(new URL(path, location.origin), body === undefined ? {} : { method: "POST", body });
const get = async <T>(path: string) => (await (await send(path)).json()) as T;

const ideas = () => get<IdeasResponse>("/api/v1/ideas");
const preview = async (id: string) =>
  (await (await send(`/api/v1/ideas/${id}/paper-preview`, "{}")).json()) as PaperPreview;

/** Every body the demo answers with, refusals included. */
async function everyBody(): Promise<unknown[]> {
  const paths = ["auth/me", "status", "ideas", "overview", "approvals", "killswitch", "alarms", "nope"];
  const posts: [string, string][] = [
    ...(await ideas()).ideas.map((i): [string, string] => [`ideas/${i.id}/paper-preview`, "{}"]),
    ["ideas/missing/paper-preview", "{}"],
    ["approvals/appr-1/approve", "{}"],
    ["killswitch/engage", '{"reason":"check"}'],
    ["killswitch/release", '{"phrase":"wrong"}'],
    ["killswitch/engage", `{"reason":"${"x".repeat(501)}"}`],
    ["killswitch/engage", "not json"],
    ["killswitch/release", '{"phrase":"RELEASE KILL SWITCH"}'],
  ];
  const bodies = await Promise.all(paths.map((p) => get<unknown>(`/api/v1/${p}`)));
  for (const [p, b] of posts) bodies.push(await (await send(`/api/v1/${p}`, b)).json());
  return bodies;
}

const MONEY_KEYS = new Set(["entry", "stop", "target", "max_loss", "charges", "total", "capital", "day_pnl"]);
/** The only numbers a demo body may hold: counts, quantities and the Problem's HTTP status. */
const COUNT_KEYS = new Set(["quantity", "qty", "open_positions", "ideas_today", "version", "status"]);

/** Paths that break the money rule; `seen` collects the money keys that were checked. */
function moneyFaults(value: unknown, seen = new Set<string>(), key = "", path = "$"): string[] {
  if (MONEY_KEYS.has(key)) {
    seen.add(key);
    return typeof value === "string" && /^-?\d+\.\d{2}$/.test(value) ? [] : [path];
  }
  if (typeof value === "number") return COUNT_KEYS.has(key) ? [] : [path];
  if (typeof value !== "object" || value === null) return [];
  return Object.entries(value).flatMap(([k, v]) =>
    moneyFaults(v, seen, Array.isArray(value) ? key : k, `${path}.${k}`),
  );
}

it("demo_money_walker_covers_every_body (demo_money_is_string)", async () => {
  const seen = new Set<string>();
  expect(moneyFaults(await everyBody(), seen)).toEqual([]);
  expect([...seen].sort()).toEqual([...MONEY_KEYS].sort());
});

it("demo_money_is_string: the walker rejects a number, other precision and unlisted numbers", () => {
  expect(moneyFaults({ capital: 100000 })).toEqual(["$.capital"]);
  expect(moneyFaults({ a: [{ entry: "2850" }, { stop: "1.234" }] })).toEqual(["$.a.0.entry", "$.a.1.stop"]);
  expect(moneyFaults({ price: 12.5 })).toEqual(["$.price"]);
});

// A blocked idea and an unknown overview figure are not here: the provisional types cannot hold them yet.
it("demo_dataset_covers_every_state: ideas", async () => {
  const body = await ideas();
  const by = Object.fromEntries(body.ideas.map((i) => [i.symbol, i]));
  expect(Object.keys(by).sort()).toEqual(["HDFCBANK", "HINDUNILVR", "MARUTI", "RELIANCE"]);
  expect(by.RELIANCE).toMatchObject({ low_evidence: false, data_delayed: false });
  expect(by.HDFCBANK).toMatchObject({ low_evidence: true, data_delayed: false });
  expect(by.HINDUNILVR).toMatchObject({ low_evidence: false, data_delayed: true });
  expect(new Set(body.ideas.map((i) => i.id)).size).toBe(4);
});

it("demo_dataset_covers_every_state: overview, approvals and one alarm", async () => {
  const overview = await get<Overview>("/api/v1/overview");
  expect(overview.capital).toBe("100000.00");
  expect(overview.day_pnl.startsWith("-")).toBe(true);
  expect(overview.execution_mode).toBe("paper");
  expect(overview.ideas_today).toBe((await ideas()).ideas.length);

  const { approvals } = await get<S["ApprovalListDto"]>("/api/v1/approvals");
  const left = approvals.map((a) => Date.parse(a.expires_at) - Date.now()).sort((a, b) => a - b);
  expect(left).toHaveLength(2);
  expect(left[0]).toBeGreaterThan(0);
  expect(left[0]).toBeLessThanOrEqual(60_000);
  expect(left[1]).toBeGreaterThan(240_000);
  for (const a of approvals) {
    expect(a.id).toMatch(/^[0-9a-f]{32}$/);
    expect(a.expires_at).toMatch(/\+05:30$/);
    expect(Date.parse(a.expires_at) - Date.parse(a.created_at)).toBe(300_000);
  }

  const alarms = await get<S["AlarmDto"][]>("/api/v1/alarms");
  expect(alarms).toHaveLength(1);
  expect((await get<S["StatusDto"]>("/api/v1/status")).alarms).toEqual(alarms);
});

it("the review figures are those of the idea clicked, within the order limits, and stale data does not pass", async () => {
  for (const idea of (await ideas()).ideas) {
    const p = await preview(idea.id);
    const { symbol, quantity, entry, stop, max_loss, total } = p.order;
    expect({ symbol, quantity, entry, stop, max_loss }).toEqual({
      symbol: idea.symbol,
      quantity: idea.quantity,
      entry: idea.entry,
      stop: idea.stop,
      max_loss: idea.max_loss,
    });
    // Test arithmetic only: the fixed strings agree with each other and stay within risk.toml.
    expect(Number(total)).toBe(quantity * Number(entry));
    expect(Number(max_loss)).toBe(quantity * (Number(entry) - Number(stop)));
    expect(Number(total)).toBeLessThanOrEqual(25_000);
    expect(Number(max_loss)).toBeLessThanOrEqual(1_000);
    expect(p.low_evidence).toBe(idea.low_evidence);
    expect(p.gate.verdict).toBe(idea.data_delayed ? "block" : "allow");
    if (idea.data_delayed) expect(p.gate.reasons.join(" ")).toContain("Stale data");
  }
});

it("an unknown idea has no preview, never another idea's figures", async () => {
  const res = await send("/api/v1/ideas/nope/paper-preview", "{}");
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ code: "not_found" });
});

it("demo_approve_leaves_list_unchanged, whatever the kill switch state", async () => {
  const before = await get<S["ApprovalListDto"]>("/api/v1/approvals");
  for (const kill of ["off", "engaged"]) {
    if (kill === "engaged") await send("/api/v1/killswitch/engage", '{"reason":""}');
    for (const a of before.approvals) {
      expect(await (await send(`/api/v1/approvals/${a.id}/approve`, "{}")).json()).toEqual({
        status: "rejected",
        message: "Demo only: nothing was sent or recorded.",
      });
    }
    await new Promise((r) => setTimeout(r, 5)); // a list stamped per request would now differ
    expect(await get("/api/v1/approvals")).toEqual(before);
  }
});

const CLAIMS = /guarantee|\bsure(ly)?\b|certain|risk[- ]?free|backtest|paper (result|trade|performance)|advi[cs]/i;
const strings = (v: unknown): string[] =>
  typeof v === "string"
    ? [v]
    : typeof v === "object" && v !== null
      ? Object.values(v).flatMap(strings)
      : [];

it("demo_text_makes_no_claims", async () => {
  const texts = strings(await everyBody());
  expect(texts.filter((t) => CLAIMS.test(t))).toEqual([]);
  expect(texts.some((t) => t.includes("made-up case"))).toBe(true); // the why lines were read
  expect(texts.some((t) => t.startsWith("Demo alarm"))).toBe(true);
  for (const bad of ["Guaranteed gain", "A sure thing", "risk-free", "From our backtest", "Paper results", "Our advice"])
    expect(bad).toMatch(CLAIMS);
});

const sources = readdirSync("src/demo/data", { recursive: true, encoding: "utf8" }).map((file) => ({
  file,
  code: readFileSync(`src/demo/data/${file}`, "utf8"),
}));
const ALLOWED_IMPORT = /^(\.\.\/\.\.\/api\/schema|\.\.\/\.\.\/features\/\w+\/types|\.\.\/\.\.\/mocks\/\w+|\.\.?\/[\w/]+)$/;
const OUTSIDE = /\bfetch\b|XMLHttpRequest|WebSocket|import\.meta|\bimport\s*\(|\brequire\b|\bdata\/|(https?|wss?):\/\//;
const importsOf = (code: string) => [...code.matchAll(/(?:from|^import)\s+"([^"]+)"/gm)].map((m) => m[1]!);

it("demo_data_has_no_outside_source", () => {
  expect(sources.map((s) => s.file).sort()).toEqual([
    "approvals.ts",
    "ideas.ts",
    "overview.ts",
    "safety.ts",
    "time.ts",
  ]);
  for (const { file, code } of sources) {
    expect(code, file).not.toMatch(OUTSIDE);
    expect(importsOf(code).filter((i) => !ALLOWED_IMPORT.test(i)), file).toEqual([]);
    // Type-only from feature code, so no demo data can reach a feature's fetch.
    expect(code, file).not.toMatch(/^import (?!type )[^\n]*\/features\//m);
  }
  expect(importsOf('import x from "../../../../data/x.json";').filter((i) => !ALLOWED_IMPORT.test(i))).toHaveLength(1);
  for (const bad of ['fetch("/x")', "new WebSocket(u)", 'import.meta.glob("*")', '"data/prices.csv"', '"https://x"'])
    expect(bad).toMatch(OUTSIDE);
});

it("every money line in the demo data is marked invented for demo", () => {
  const unmarked = sources.flatMap(({ file, code }) =>
    code
      .split("\n")
      .filter((l) => /"-?\d+\.\d{2}"/.test(l) && !l.includes("// invented for demo"))
      .map((l) => `${file}: ${l.trim()}`),
  );
  expect(unmarked).toEqual([]);
});
