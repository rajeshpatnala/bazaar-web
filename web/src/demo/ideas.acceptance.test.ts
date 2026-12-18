// Acceptance tests for BZ-LIVE slice 45d: demo ideas and their paper previews (AC-458, 459, 466).
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { makePreview } from "../mocks/orders";
import {
  allBodies,
  claimProblems,
  delayedProblems,
  isText,
  limitProblems,
  previewProblems,
  riskLimits,
  texts,
} from "./test/checkers";
import { call, get, type Json, loadDemo, NOW } from "./test/demo";

const SYMBOLS = ["HDFCBANK", "HINDUNILVR", "INFY", "MARUTI", "RELIANCE", "TCS"];
/** TCS is blocked (AC-356), so it has no preview. */
const OPEN = SYMBOLS.filter((s) => s !== "TCS");
const MONEY = /^\d+\.\d{2}$/;
const HOUR = 3_600_000;

const previewPath = (id: string) => `/api/v1/ideas/${encodeURIComponent(id)}/paper-preview`;

async function pairs(): Promise<{ idea: Json; preview: Json }[]> {
  const { ideas } = await get("/api/v1/ideas");
  const out: { idea: Json; preview: Json }[] = [];
  for (const idea of ideas as Json[]) {
    if (idea.blocked) continue; // the blocked TCS idea has no preview (AC-356)
    const r = await call("POST", previewPath(idea.id));
    expect(r.status, idea.id).toBe(200);
    out.push({ idea, preview: r.body });
  }
  expect(out.map((p) => p.idea.symbol).sort()).toEqual(OPEN);
  return out;
}

const sample = (file: string) => readFileSync(`src/demo/samples/${file}`, "utf8");

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  await loadDemo();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("slice 45d demo ideas", () => {
  it("ac458 demo_dataset_covers_every_state: every unblocked symbol, with allowed, low evidence and stale", async () => {
    const all = await pairs();
    const listed: Json[] = (await get("/api/v1/ideas")).ideas;
    expect(listed.map((i) => i.symbol).sort()).toEqual(SYMBOLS);
    expect(new Set(listed.map((i) => i.id)).size).toBe(SYMBOLS.length);
    const allowed = all.filter(
      (p) => !p.idea.data_delayed && !p.idea.low_evidence && p.preview.gate.verdict === "allow",
    );
    expect(allowed.length, "an allowed idea").toBeGreaterThan(0);
    expect(
      all.some((p) => p.idea.low_evidence === true),
      "a low evidence idea",
    ).toBe(true);
    expect(
      all.some((p) => p.idea.data_delayed === true),
      "a stale data idea",
    ).toBe(true);
    for (const { idea } of all) {
      // The whole of the UI's `Idea` type.
      expect(
        Object.keys(idea)
          .filter((k) => k !== "blocked")
          .sort(),
        idea.id,
      ).toEqual([
        "data_delayed",
        "entry",
        "id",
        "low_evidence",
        "max_loss",
        "quantity",
        "regime",
        "side",
        "stop",
        "symbol",
        "target",
        "why",
      ]);
      expect(["buy", "sell"], idea.id).toContain(idea.side);
      expect(isText(idea.id) && isText(idea.regime), idea.id).toBe(true);
      expect(typeof idea.low_evidence, idea.id).toBe("boolean");
      expect(typeof idea.data_delayed, idea.id).toBe("boolean");
      expect(Number.isInteger(idea.quantity) && idea.quantity > 0, idea.id).toBe(true);
      expect(idea.why.length > 0 && idea.why.every(isText), idea.id).toBe(true);
    }
  });

  it("ac458 demo_money_is_string: every money field of ideas and previews has 2 decimals", async () => {
    for (const { idea, preview } of await pairs()) {
      for (const k of ["entry", "stop", "target", "max_loss"]) {
        expect(typeof idea[k], `${idea.id} ${k}`).toBe("string");
        expect(idea[k], `${idea.id} ${k}`).toMatch(MONEY);
      }
      for (const k of ["entry", "stop", "max_loss", "charges", "total"]) {
        expect(typeof preview.order[k], `${idea.id} order.${k}`).toBe("string");
        expect(preview.order[k], `${idea.id} order.${k}`).toMatch(MONEY);
      }
    }
  });

  it("ac458 demo_preview_matches_idea: each idea's preview carries that idea's own values", async () => {
    const sources = readdirSync("src/demo/samples", { encoding: "utf8" })
      .filter((f) => !/\.test\./.test(f))
      .map(sample)
      .join("\n");
    for (const { idea, preview } of await pairs()) {
      expect(previewProblems(idea, preview)).toEqual([]);
      expect(Object.keys(preview.order).sort(), idea.id).toEqual([
        "charges",
        "entry",
        "max_loss",
        "quantity",
        "side",
        "stop",
        "symbol",
        "total",
      ]);
      expect(preview.execution_mode, idea.id).toBe("paper");
      expect(["allow", "block"], idea.id).toContain(preview.gate.verdict);
      expect(preview.gate.reasons.length, idea.id).toBeGreaterThan(0);
      expect(preview.gate.reasons.every(isText), idea.id).toBe(true);
      expect(isText(preview.approval_id), idea.id).toBe(true);
      expect(Number.isInteger(preview.version), idea.id).toBe(true);
      expect(Date.parse(preview.expires_at), `${idea.id} expires_at`).toBeGreaterThan(NOW);
      // Fixed in a data file, never computed: the very text of each value is in the source.
      for (const k of ["charges", "total"]) {
        expect(sources, `${idea.id} ${k} ${preview.order[k]}`).toContain(`"${preview.order[k]}"`);
      }
    }
  });

  it("ac458 demo_preview_matches_idea: guard proof, another idea's preview is caught", async () => {
    const all = await pairs();
    for (const [n, { idea }] of all.entries()) {
      const other = all[(n + 1) % all.length]!.preview;
      expect(previewProblems(idea, other), idea.id).not.toEqual([]);
    }
    expect(previewProblems(all[0]!.idea, makePreview())).not.toEqual([]);
  });

  it("ac458 demo_preview_matches_idea: only the times are computed, stamped when each answer is made", async () => {
    const ideasBefore = await get("/api/v1/ideas");
    const before = await pairs();
    vi.setSystemTime(NOW + HOUR);
    const ideasAfter = await get("/api/v1/ideas");
    const after = await pairs();
    const moved = (a: string, b: string) => Date.parse(b) - Date.parse(a);
    expect(moved(ideasBefore.as_of, ideasAfter.as_of)).toBe(HOUR);
    expect(Date.parse(ideasBefore.as_of)).toBeLessThanOrEqual(NOW);
    expect(ideasAfter.ideas).toEqual(ideasBefore.ideas);
    for (const [n, { idea, preview }] of before.entries()) {
      const later = after[n]!.preview;
      expect(moved(preview.as_of, later.as_of), `${idea.id} as_of`).toBe(HOUR);
      expect(moved(preview.expires_at, later.expires_at), `${idea.id} expires_at`).toBe(HOUR);
      expect(Date.parse(preview.as_of), `${idea.id} as_of`).toBeLessThanOrEqual(NOW);
      expect(Date.parse(later.expires_at), `${idea.id} expires_at`).toBeGreaterThan(NOW + HOUR);
      expect(later.order, idea.id).toEqual(preview.order);
      expect(later.gate, idea.id).toEqual(preview.gate);
      expect(later.low_evidence, idea.id).toBe(preview.low_evidence);
    }
  });

  it.each(["unknown-id", "appr-1", "constructor", "__proto__", "toString", "zq-echo-7731"])(
    "ac458 demo_preview_matches_idea: unknown idea id %s is a 404 not_found problem",
    async (id) => {
      const res = await fetch(new URL(previewPath(id), location.origin), { method: "POST" });
      expect(res.status).toBe(404);
      expect(res.headers.get("content-type")).toContain("application/problem+json");
      const raw = await res.text();
      const body = JSON.parse(raw) as Json;
      expect(body).toMatchObject({ status: 404, code: "not_found" });
      expect(body.order).toBeUndefined();
      expect(body.approval_id).toBeUndefined();
      for (const s of SYMBOLS) expect(raw).not.toContain(s);
      // The id from the path is only a lookup key.
      if (id === "zq-echo-7731") expect(raw).not.toContain(id);
    },
  );

  it("ac458 demo_preview_matches_idea: a near miss of a real idea id is not that idea", async () => {
    const { ideas } = await get("/api/v1/ideas");
    for (const idea of ideas as Json[]) {
      const r = await call("POST", previewPath(`${idea.id}x`));
      expect(r.status, idea.id).toBe(404);
      expect(r.body.code, idea.id).toBe("not_found");
    }
  });

  it("ac459 demo_text_makes_no_claims", async () => {
    const bodies = await allBodies();
    expect(texts(bodies["GET ideas"]).length).toBeGreaterThan(10);
    expect(texts(bodies["GET alarms"]).length).toBeGreaterThan(0);
    const previews = Object.keys(bodies).filter((k) => k.startsWith("POST preview "));
    expect(previews).toHaveLength(OPEN.length);
    for (const [name, body] of Object.entries(bodies))
      expect(claimProblems(body), name).toEqual([]);
  });

  it.each([
    "Guaranteed to rise.",
    "A sure thing.",
    "This is a risk-free trade.",
    "Paper results show a gain.",
    "Based on paper trading results.",
    "The backtest was strong.",
    "Our advice: buy now.",
  ])("ac459 demo_text_makes_no_claims: guard proof, %j is caught", async (line) => {
    const ideas = await get("/api/v1/ideas");
    expect(claimProblems(ideas)).toEqual([]);
    ideas.ideas[0].why.push(line);
    expect(claimProblems(ideas)).not.toEqual([]);
  });

  it("ac466 demo_allowed_ideas_fit_risk_limits: every allowed idea and preview fits config/risk.toml", async () => {
    const limits = riskLimits();
    const all = await pairs();
    expect(all.filter((p) => p.preview.gate.verdict === "allow").length).toBeGreaterThan(0);
    for (const { idea, preview } of all) {
      expect(limitProblems(idea, preview, limits)).toEqual([]);
      expect(preview.low_evidence, `${idea.id} low_evidence`).toBe(idea.low_evidence);
    }
  });

  it("ac466 demo_allowed_ideas_fit_risk_limits: a delayed idea's preview is blocked and says why", async () => {
    const delayed = (await pairs()).filter((p) => p.idea.data_delayed === true);
    expect(delayed.length).toBeGreaterThan(0);
    for (const { idea, preview } of delayed) {
      expect(preview.gate.verdict, idea.id).toBe("block");
      expect(delayedProblems(idea, preview)).toEqual([]);
    }
  });

  it("ac466 demo_allowed_ideas_fit_risk_limits: guard proof, over a limit or an allowed stale one is caught", async () => {
    const limits = riskLimits();
    const all = await pairs();
    const good = all.find((p) => p.preview.gate.verdict === "allow")!;
    const broken = (order: Json) => ({
      ...good.preview,
      order: { ...good.preview.order, ...order },
    });
    // Charges that alone are over the risk budget; then a quantity far past the notional cap.
    const charges = ((limits.maxRisk + 1) / 100).toFixed(2);
    expect(limitProblems(good.idea, broken({ charges }), limits).join()).toContain("max loss");
    expect(limitProblems(good.idea, broken({ quantity: 1_000_000 }), limits).join()).toContain(
      "notional",
    );
    expect(
      limitProblems({ ...good.idea, quantity: 1_000_000 }, good.preview, limits).join(),
    ).toContain("notional");
    expect(limitProblems(good.idea, broken({ charges: 1 }), limits)).not.toEqual([]);
    // The shared mock preview is the one demo mode must no longer serve.
    const mock = makePreview();
    expect(limitProblems({ id: "mock", ...mock.order }, mock, limits)).not.toEqual([]);
    const stale = all.find((p) => p.idea.data_delayed === true)!;
    const allowed = { ...stale.preview, gate: { ...stale.preview.gate, verdict: "allow" } };
    expect(delayedProblems(stale.idea, allowed)).not.toEqual([]);
  });

  it("ac452 the 45d and 45e samples are reached only through demo/handlers.ts", () => {
    const importers = readdirSync("src", { recursive: true, encoding: "utf8" })
      .map((f) => f.replaceAll("\\", "/"))
      .filter((f) => /\.tsx?$/.test(f) && !/\.test\.|(^|\/)test\//.test(f))
      .filter((f) => !f.startsWith("demo/samples/") && f !== "demo/handlers.ts")
      .filter((f) =>
        /["'][^"']*samples\/(ideas|approvals|overview)["']/.test(readFileSync(`src/${f}`, "utf8")),
      );
    expect(importers).toEqual([]);
    for (const name of ["ideas", "overview"])
      expect(readFileSync("src/demo/handlers.ts", "utf8")).toMatch(
        new RegExp(`samples/${name}["']`),
      );
  });
});
