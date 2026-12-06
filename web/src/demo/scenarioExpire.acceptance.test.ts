// Acceptance tests for BZ-LIVE slice 49 (AC-492): each expire read gets its own window; an invalid as_of is not valid.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { parseIdeas } from "../features/ideas/queries";
import { server } from "../mocks/server";
import { call, DELAYED, type Json, NOW } from "./test/demo";

async function use(scenario: "normal" | "stale" | "expire") {
  vi.resetModules();
  const { demoHandlers } = await import("./handlers");
  const { applyScenario } = await import("./scenario");
  server.resetHandlers(...applyScenario(scenario, demoHandlers));
}
const preview = async (id: string): Promise<Json> =>
  (await call("POST", `/api/v1/ideas/${id}/paper-preview`)).body;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
});
afterEach(() => {
  vi.useRealTimers();
});

describe("slice 49 test strength", () => {
  it("ac492 demo_expire_second_read_gets_own_window: a later read is 15 s from its own time, not the first", async () => {
    await use("expire");
    const first = await preview("demo-reliance");
    expect(Date.parse(first.expires_at)).toBe(NOW + 15_000);
    vi.setSystemTime(NOW + 600_000);
    const second = await preview("demo-reliance");
    expect(Date.parse(second.expires_at)).toBe(NOW + 600_000 + 15_000);
    expect(second.expires_at).not.toBe(first.expires_at);
  });

  it("ac492 demo_stale_idea_infy_stays_block: the stale preview of demo-infy is a block with the delayed reason", async () => {
    await use("stale");
    const p = await preview("demo-infy");
    expect(p.gate).toEqual({ verdict: "block", reasons: [DELAYED] });
  });

  it.each([
    ["not a time", "not a time"],
    ["empty", ""],
    ["a month 13", "2026-13-01T10:00:00+05:30"],
    ["a number", 1_700_000_000],
    ["null", null],
    ["missing", undefined],
  ])("ac492 ideas_invalid_as_of_is_not_valid: %s is refused as bad_shape", (_n, as_of) => {
    let error: unknown;
    try {
      parseIdeas({ ideas: [], as_of });
    } catch (e) {
      error = e;
    }
    expect(error, "an invalid as_of must be refused").toBeDefined();
    expect((error as { code?: string }).code).toBe("bad_shape");
  });

  it("ac492 ideas_invalid_as_of_is_not_valid: a valid as_of with no ideas is accepted (control)", () => {
    expect(() => parseIdeas({ ideas: [], as_of: "2026-12-01T10:00:00+05:30" })).not.toThrow();
  });
});
