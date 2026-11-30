// Acceptance test for BZ-LIVE slice 45d on the ideas screen, with the demo handlers (AC-458).
import { screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { card, openDemo } from "./test/screens";

const SYMBOLS = ["RELIANCE", "HDFCBANK", "INFY", "HINDUNILVR", "MARUTI"];

vi.setConfig({ testTimeout: 20_000 });

afterEach(() => {
  vi.unstubAllEnvs();
});

describe("slice 45d demo screens", () => {
  it("ac458 demo_dataset_covers_every_state: the ideas screen shows all five symbols and every state", async () => {
    await openDemo("/ideas");
    for (const s of SYMBOLS) expect(await card(s)).toBeVisible();
    expect(screen.getAllByText("Low evidence").length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText("Data delayed").length).toBeGreaterThanOrEqual(1);
  });
});
