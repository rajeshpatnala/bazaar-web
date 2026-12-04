// Acceptance test for BZ-LIVE slice 45e: the kill switch keep-state check fails against a switch that forgets (AC-464).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { safetyHandlers } from "../mocks/safety";
import { server } from "../mocks/server";
import { expectKeepsState, loadDemo } from "./test/killSwitch";

beforeEach(loadDemo);
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("slice 45e demo kill switch guard proof", () => {
  it("ac464 guard proof: the stateless mock, a switch that forgets, fails the keep-state check", async () => {
    server.resetHandlers(...safetyHandlers);
    await expect(expectKeepsState()).rejects.toThrow();
  });
});
