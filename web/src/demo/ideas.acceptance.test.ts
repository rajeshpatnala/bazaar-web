/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// Acceptance tests for BZ-LIVE slice 45d: demo ideas and their paper previews (AC-458, 459).
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { allBodies, claimProblems, isText, previewProblems, texts } from "./test/checkers";
import { call, get, type Json, loadDemo, NOW } from "./test/demo";

const SYMBOLS = ["HDFCBANK", "HINDUNILVR", "INFY", "MARUTI", "RELIANCE"];

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  await loadDemo();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("slice 45d demo ideas", () => {
  it("ac458 demo_preview_matches_idea: each idea's preview carries that idea's own values", async () => {
    const { ideas } = await get("/api/v1/ideas");
    expect(ideas).toHaveLength(SYMBOLS.length);
    const sources = readdirSync("src/demo/data", { encoding: "utf8" })
      .filter((f) => !/\.test\./.test(f))
      .map((f) => readFileSync(`src/demo/data/${f}`, "utf8"))
      .join("\n");
    for (const idea of ideas as Json[]) {
      const r = await call("POST", `/api/v1/ideas/${idea.id}/paper-preview`);
      expect(r.status, idea.id).toBe(200);
      expect(previewProblems(idea, r.body)).toEqual([]);
      expect(Object.keys(r.body.order).sort(), idea.id).toEqual([
        "charges",
        "entry",
        "max_loss",
        "quantity",
        "side",
        "stop",
        "symbol",
        "total",
      ]);
      expect(r.body.execution_mode).toBe("paper");
      expect(r.body.gate.verdict).toBe("allow");
      expect(isText(r.body.approval_id) && Number.isInteger(r.body.version)).toBe(true);
      expect(Date.parse(r.body.expires_at), `${idea.id} expires_at`).toBeGreaterThan(NOW);
      // Fixed in a data file, never computed: the very text of each value is in the source.
      for (const k of ["charges", "total"]) {
        expect(sources, `${idea.id} ${k} ${r.body.order[k]}`).toContain(`"${r.body.order[k]}"`);
      }
    }
  });

  it.each(["unknown-id", "idea-999", "constructor", "__proto__"])(
    "ac458 demo_preview_matches_idea: unknown idea id %s is a 404 not_found problem",
    async (id) => {
      const res = await fetch(new URL(`/api/v1/ideas/${id}/paper-preview`, location.origin), {
        method: "POST",
      });
      expect(res.status).toBe(404);
      expect(res.headers.get("content-type")).toContain("application/problem+json");
      const body = (await res.json()) as Json;
      expect(body).toMatchObject({ status: 404, code: "not_found" });
      expect(body.order).toBeUndefined();
    },
  );

  it("ac459 demo_text_makes_no_claims", async () => {
    const bodies = await allBodies();
    expect(texts(bodies["GET ideas"]).length).toBeGreaterThan(10);
    for (const [name, body] of Object.entries(bodies))
      expect(claimProblems(body), name).toEqual([]);
  });
});
