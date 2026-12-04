import { afterEach, expect, it, vi } from "vitest";
import { call, get, loadDemo, NOW } from "./test/demo";

afterEach(() => vi.useRealTimers());

it("demo_approval_times_stay_fixed", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  await loadDemo();
  const before = await get("/api/v1/approvals");
  vi.setSystemTime(NOW + 60_000);
  await call("POST", `/api/v1/approvals/${before.approvals[0].id}/approve`, { version: 1 });
  expect(await get("/api/v1/approvals")).toEqual(before);
});
