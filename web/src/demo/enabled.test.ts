import { describe, expect, it } from "vitest";
import { demoEnabled, startMode } from "./enabled";

describe("demo guard", () => {
  it("demo_disabled_outside_dev", () => {
    expect(demoEnabled({ DEV: true, VITE_DEMO: "1" })).toBe(true);
    expect(demoEnabled({ DEV: false, VITE_DEMO: "1" })).toBe(false);
    expect(demoEnabled({ DEV: true })).toBe(false);
    for (const flag of ["", "0", "true", "yes", " 1", "1 ", "11"]) {
      expect(demoEnabled({ DEV: true, VITE_DEMO: flag })).toBe(false);
    }
    expect(startMode({ DEV: false, VITE_DEMO: "1" })).toBe("none");
  });

  it("demo_never_starts_mock_worker: demo wins when both flags are set", () => {
    expect(startMode({ DEV: true, VITE_DEMO: "1", VITE_MOCK_API: "1" })).toBe("demo");
  });

  it("mock_worker_needs_dev", () => {
    expect(startMode({ DEV: true, VITE_MOCK_API: "1" })).toBe("mock");
    expect(startMode({ DEV: false, VITE_MOCK_API: "1" })).toBe("none");
    expect(startMode({ DEV: false, VITE_MOCK_API: "1", VITE_DEMO: "1" })).toBe("none");
    expect(startMode({ DEV: true, VITE_MOCK_API: "true" })).toBe("none");
    expect(startMode({ DEV: true })).toBe("none");
  });
});
