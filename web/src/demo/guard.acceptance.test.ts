// Acceptance tests for BZ-LIVE slice 45a: the pure start-up guards (AC-452, AC-460).
import { describe, expect, it } from "vitest";
import { demoEnabled, startMode } from "./enabled";

type Env = Parameters<typeof startMode>[0];
const env = (o: Record<string, unknown>) => o as unknown as Env;

describe("slice 45a guards", () => {
  it("ac452 demo_disabled_outside_dev: only DEV with VITE_DEMO exactly '1' enables demo", () => {
    expect(demoEnabled(env({ DEV: true, VITE_DEMO: "1" }))).toBe(true);
    expect(demoEnabled(env({ DEV: false, VITE_DEMO: "1" }))).toBe(false);
    expect(demoEnabled(env({ DEV: false }))).toBe(false);
    expect(demoEnabled(env({ DEV: true }))).toBe(false);
    for (const v of ["", "0", "true", "TRUE", "yes", "01", "1 ", " 1", "11", undefined]) {
      expect(demoEnabled(env({ DEV: true, VITE_DEMO: v })), `VITE_DEMO=${JSON.stringify(v)}`).toBe(
        false,
      );
    }
  });

  it("ac460 demo_never_starts_mock_worker: with both flags set, demo wins", () => {
    expect(startMode(env({ DEV: true, VITE_DEMO: "1", VITE_MOCK_API: "1" }))).toBe("demo");
    expect(startMode(env({ DEV: true, VITE_DEMO: "1" }))).toBe("demo");
  });

  it("ac460 mock_worker_needs_dev: the mock mode needs DEV and VITE_MOCK_API exactly '1'", () => {
    expect(startMode(env({ DEV: true, VITE_MOCK_API: "1" }))).toBe("mock");
    expect(startMode(env({ DEV: false, VITE_MOCK_API: "1" }))).toBe("none");
    expect(startMode(env({ DEV: false, VITE_MOCK_API: "1", VITE_DEMO: "1" }))).toBe("none");
    expect(startMode(env({ DEV: true }))).toBe("none");
    for (const v of ["", "0", "true"]) {
      expect(
        startMode(env({ DEV: true, VITE_MOCK_API: v })),
        `VITE_MOCK_API=${JSON.stringify(v)}`,
      ).toBe("none");
    }
    // A demo flag that is not exactly "1" does not hide the mock flag, and does not start demo.
    expect(startMode(env({ DEV: true, VITE_DEMO: "true", VITE_MOCK_API: "1" }))).toBe("mock");
  });
});
