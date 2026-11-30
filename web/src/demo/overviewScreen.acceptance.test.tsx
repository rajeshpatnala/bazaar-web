// Acceptance test for BZ-LIVE slice 45e on the home screen, with the demo handlers (AC-458).
import { screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { openDemo } from "./test/screens";

vi.setConfig({ testTimeout: 20_000 });

afterEach(() => {
  vi.unstubAllEnvs();
});

describe("slice 45e demo screens", () => {
  it("ac458 the home screen shows the overview", async () => {
    await openDemo("/");
    expect(
      await screen.findByRole("heading", { name: /Practice account/ }, { timeout: 5_000 }),
    ).toBeVisible();
    expect(screen.queryByText("Could not load the overview.")).toBeNull();
  });
});
