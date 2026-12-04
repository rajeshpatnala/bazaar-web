// Slice 45d (AC-458 ideas and preview, AC-459, AC-466): the demo ideas and their paper previews.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { parsePreview } from "../features/orders/queries";
import { call, get, loadDemo, NOW, type Json } from "./test/demo";

beforeEach(loadDemo);
afterEach(() => vi.useRealTimers());

const preview = async (id: string) =>
  parsePreview((await call("POST", `/api/v1/ideas/${id}/paper-preview`)).body);

async function all() {
  const ideas: Json[] = (await get("/api/v1/ideas")).ideas;
  return Promise.all(ideas.map(async (idea) => ({ idea, p: await preview(idea.id) })));
}

const MONEY = /^-?\d+\.\d{2}$/;
const paise = (s: string) => {
  expect(s).toMatch(MONEY);
  return Number(s.replace(".", ""));
};
/** Read from the file, never a literal; a missing key fails the test. */
const limit = (key: string) => {
  const found = new RegExp(`^${key} = "([\\d.]+)"`, "m").exec(
    readFileSync("../config/risk.toml", "utf8"),
  )?.[1];
  expect(found, key).toBeDefined();
  return Number(found);
};

describe("demo ideas and previews", () => {
  it("demo_dataset_covers_every_state", async () => {
    const rows = await all();
    expect(rows.map((r) => r.idea.symbol)).toEqual([
      "RELIANCE",
      "HDFCBANK",
      "INFY",
      "HINDUNILVR",
      "MARUTI",
    ]);
    expect(new Set(rows.map((r) => r.idea.id)).size).toBe(5);
    expect(new Set(rows.map((r) => r.p.approval_id)).size).toBe(5);
    expect(rows.some((r) => r.p.gate.verdict === "allow" && !r.idea.low_evidence)).toBe(true);
    expect(rows.some((r) => r.p.gate.verdict === "allow" && r.idea.low_evidence)).toBe(true);
    expect(rows.some((r) => r.idea.data_delayed)).toBe(true);
    for (const { idea, p } of rows) {
      expect(p.gate.verdict, idea.symbol).toBe(idea.data_delayed ? "block" : "allow");
      expect(p.gate.reasons.length, idea.symbol).toBeGreaterThan(0);
      if (idea.data_delayed) expect(p.gate.reasons.join(" ")).toMatch(/delayed/);
    }
  });

  it("demo_preview_matches_idea, with every money figure a 2-decimal string", async () => {
    for (const { idea, p } of await all()) {
      const { symbol, side, entry, stop, quantity, max_loss } = idea;
      expect(p.order).toMatchObject({ symbol, side, entry, stop, quantity, max_loss });
      expect(p.low_evidence).toBe(idea.low_evidence);
      expect(p.execution_mode).toBe("paper");
      for (const m of [entry, stop, idea.target, max_loss, p.order.charges, p.order.total])
        expect(m).toMatch(MONEY);
      // The fixed figures agree with each other (checked here, never computed by the demo).
      expect(paise(p.order.total), symbol).toBe(quantity * paise(entry));
      expect(paise(max_loss), symbol).toBe(quantity * Math.abs(paise(entry) - paise(stop)));
      const up = side === "buy" ? 1 : -1;
      expect(up * (paise(entry) - paise(stop)), symbol).toBeGreaterThan(0);
      expect(up * (paise(idea.target) - paise(entry)), symbol).toBeGreaterThan(0);
    }
  });

  it("demo_allowed_ideas_fit_risk_limits", async () => {
    const cash = limit("paper_starting_cash_inr") * 100;
    const maxRisk = (cash * limit("max_risk_per_trade_pct")) / 100;
    const maxNotional = Math.min(
      (cash * limit("max_position_value_pct")) / 100,
      limit("max_notional_per_order_inr") * 100,
    );
    for (const { idea, p } of await all()) {
      // Every idea fits, blocked ones too: no card shows a size the limits would refuse.
      expect(paise(idea.max_loss) + paise(p.order.charges), idea.symbol).toBeLessThanOrEqual(
        maxRisk,
      );
      expect(idea.quantity * paise(idea.entry), idea.symbol).toBeLessThanOrEqual(maxNotional);
    }
  });

  it("demo times are stamped when the answer is made", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    for (const at of [NOW, NOW + 3_600_000]) {
      vi.setSystemTime(at);
      const list = await get("/api/v1/ideas");
      const p = await preview(list.ideas[0].id);
      expect([Date.parse(list.as_of), Date.parse(p.as_of), Date.parse(p.expires_at)]).toEqual([
        at,
        at,
        at + 300_000,
      ]);
      expect(p.expires_at).toMatch(/\+05:30$/);
    }
  });

  it.each(["idea-1", "nope", "constructor", "__proto__", "demo-reliance%20"])(
    "an unknown idea id (%s) is a 404 not_found that echoes nothing and carries no figures",
    async (id) => {
      const res = await call("POST", `/api/v1/ideas/${id}/paper-preview`);
      expect(res.status).toBe(404);
      expect(res.body).toMatchObject({ status: 404, code: "not_found" });
      expect(res.body).not.toHaveProperty("order");
      expect(JSON.stringify(res.body)).not.toContain(id);
    },
  );

  it("demo_text_makes_no_claims", async () => {
    const texts: string[] = [];
    for (const { idea, p } of await all()) texts.push(idea.regime, ...idea.why, ...p.gate.reasons);
    for (const a of await get("/api/v1/alarms")) texts.push(a.message);
    for (const t of texts) {
      expect(t).not.toMatch(
        /paper results?|back-?test|advice|advis|recommend|guarantee|\bsure(ly)?\b|certain|risk[- ]?free/i,
      );
    }
  });
});
