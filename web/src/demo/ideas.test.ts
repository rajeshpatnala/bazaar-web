// Slice 45d (AC-458 ideas and preview, AC-459): the demo ideas and their paper previews.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { parsePreview } from "../features/orders/queries";
import { approvalTtlMs, limitProblems, riskLimits } from "./test/checkers";
import { call, get, loadDemo, NOW, type Json } from "./test/demo";

beforeEach(loadDemo);
afterEach(() => vi.useRealTimers());

const preview = async (id: string) =>
  parsePreview((await call("POST", `/api/v1/ideas/${id}/paper-preview`)).body);

/** Every idea that can be previewed: a blocked idea has no preview (see the blocked test). */
async function all() {
  const ideas: Json[] = (await get("/api/v1/ideas")).ideas;
  return Promise.all(
    ideas.filter((i) => !i.blocked).map(async (idea) => ({ idea, p: await preview(idea.id) })),
  );
}

const MONEY = /^-?\d+\.\d{2}$/;
const paise = (s: string) => {
  expect(s).toMatch(MONEY);
  return Number(s.replace(".", ""));
};

describe("demo ideas and previews", () => {
  it("demo_blocked_idea_unsized: TCS is blocked, has no size and no preview", async () => {
    const list = (await get("/api/v1/ideas")).ideas as Json[];
    expect(list.map((i) => i.symbol).join()).toBe("RELIANCE,HDFCBANK,INFY,HINDUNILVR,MARUTI,TCS");
    const tcs = list.find((i) => i.id === "demo-tcs")!;
    expect(tcs).toMatchObject({
      side: "buy",
      quantity: null,
      max_loss: null,
      blocked: { rule: "G07" },
    });
    expect(tcs.blocked.reason).toBe(
      "In this invented example, the company reports results today, so new entries are blocked.",
    );
    const res = await call("POST", "/api/v1/ideas/demo-tcs/paper-preview");
    expect(res.status).toBe(404);
    expect(res.body).toMatchObject({
      code: "not_found",
      detail: "This demo idea is blocked, so there is nothing to review.",
    });
    expect((await get("/api/v1/overview")).ideas_today).toBe(list.length);
  });

  it("demo_dataset_covers_every_state, and each preview names its rules", async () => {
    const rows = await all();
    const symbols = rows.map((r) => r.idea.symbol).join();
    expect(symbols).toBe("RELIANCE,HDFCBANK,INFY,HINDUNILVR,MARUTI");
    expect(new Set(rows.map((r) => r.idea.id)).size).toBe(5);
    expect(new Set(rows.map((r) => r.p.approval_id)).size).toBe(5);
    expect(rows.some((r) => r.p.gate.verdict === "allow" && !r.idea.low_evidence)).toBe(true);
    expect(rows.some((r) => r.idea.low_evidence)).toBe(true);
    expect(rows.some((r) => r.idea.data_delayed)).toBe(true);
    for (const { idea, p } of rows) {
      const refused = idea.data_delayed || idea.low_evidence;
      expect(p.gate.verdict, idea.symbol).toBe(refused ? "block" : "allow");
      expect(p.gate.reasons.length, idea.symbol).toBeGreaterThan(0);
      const reasons = p.gate.reasons.join(" ");
      if (idea.data_delayed) expect(reasons).toMatch(/Data freshness \(G15\).*delayed/);
      else if (!refused) expect(reasons).toMatch(/no safety rules are run.*G02.*G14/);
    }
  });

  it("demo_low_evidence_preview_names_evidence_rule", async () => {
    const weak = (await all()).filter((r) => r.idea.low_evidence);
    expect(weak.length).toBeGreaterThan(0);
    for (const { idea, p } of weak) {
      expect(p.low_evidence, idea.symbol).toBe(true);
      expect(p.gate.verdict, idea.symbol).toBe("block");
      expect(p.gate.reasons.join(" "), idea.symbol).toMatch(/Evidence bar \(G01\).*typed reason/);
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

  it("demo_delayed_preview_shows_old_data; times are per answer, TTL is the config's", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    for (const at of [NOW, NOW + 3_600_000]) {
      vi.setSystemTime(at);
      expect(Date.parse((await get("/api/v1/ideas")).as_of)).toBe(at);
      for (const { idea, p } of await all()) {
        const age = idea.data_delayed ? 20 * 60_000 : 0;
        expect(Date.parse(p.as_of), idea.symbol).toBe(at - age);
        // The window runs from the request, so a delayed preview is not shown as expired.
        expect(Date.parse(p.expires_at), idea.symbol).toBe(at + approvalTtlMs());
        if (!age) expect(Date.parse(p.expires_at) - Date.parse(p.as_of)).toBe(approvalTtlMs());
        expect(p.expires_at).toMatch(/\+05:30$/);
      }
    }
  });

  const UNKNOWN = ["idea-1", "nope", "constructor", "__proto__", "demo-reliance%20"];
  it.each(UNKNOWN)("unknown idea id %s: a bare 404 not_found, no echo", async (id) => {
    const res = await call("POST", `/api/v1/ideas/${id}/paper-preview`);
    expect(res.status).toBe(404);
    expect(res.body).toMatchObject({ status: 404, code: "not_found" });
    expect(res.body).not.toHaveProperty("order");
    expect(JSON.stringify(res.body)).not.toContain(id);
  });

  it("demo_limits_count_the_charges_buffer: small charges still reserve the configured floor", () => {
    const limits = riskLimits();
    const check = (maxLoss: number) => {
      const f = { quantity: 1, entry: "100.00", max_loss: (maxLoss / 100).toFixed(2) };
      // One paisa under the floor, so any configured floor above zero works.
      const charges = ((limits.minBuffer - 1) / 100).toFixed(2);
      const p = { gate: { verdict: "allow" }, order: { ...f, charges } };
      return limitProblems({ id: "x", ...f }, p, limits);
    };
    expect(limits.minBuffer).toBeGreaterThan(0);
    expect(check(limits.maxRisk - limits.minBuffer)).toEqual([]);
    expect(check(limits.maxRisk - limits.minBuffer + 1).join()).toContain("max loss");
  });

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
