import { describe, expect, it } from "vitest";
import { ideasFixture } from "../../mocks/ideas";
import { parseIdeas } from "./queries";

const answer = (over: Record<string, unknown>) => ({
  ideas: [{ ...ideasFixture[0], ...over }],
  as_of: "2026-12-01T10:00:00+05:30",
});

describe("ideas answer shape fails closed (RISK-248-1, -2)", () => {
  it("accepts the fixture idea", () => {
    expect(() => parseIdeas(answer({}))).not.toThrow();
  });

  it.each([
    ["missing low_evidence", { low_evidence: undefined }],
    ["null low_evidence", { low_evidence: null }],
    ["text data_delayed", { data_delayed: "false" }],
    ["missing data_delayed", { data_delayed: undefined }],
    ["empty id", { id: "" }],
    ["empty symbol", { symbol: " " }],
    ["a side that is not buy or sell", { side: "hold" }],
    ["entry without decimals", { entry: "100" }],
    ["a numeric stop", { stop: 95 }],
    ["a missing target", { target: undefined }],
  ])("ideas_shape_rejects_missing_low_evidence: %s", (_n, over) => {
    expect(() => parseIdeas(answer(over))).toThrow();
  });

  it.each([
    ["zero", "0.00"],
    ["negative", "-20.00"],
    ["signed", "+20.00"],
  ])("ideas_shape_rejects_nonpositive_max_loss: %s", (_n, max_loss) => {
    expect(() => parseIdeas(answer({ max_loss }))).toThrow();
  });
});
