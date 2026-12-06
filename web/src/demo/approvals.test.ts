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

it("demo_listed_approvals_come_from_sized_ideas (RISK-248-4)", async () => {
  const { demoIdeaList } = await import("./samples/ideas");
  const { demoApprovals, demoPreview } = await import("./samples/approvals");
  const rows = demoApprovals().approvals;
  expect(rows.length).toBeGreaterThan(0);
  for (const r of rows) {
    const idea = demoIdeaList.find((i) => i.symbol === r.symbol && i.side === r.side);
    expect(idea, r.id).toBeDefined();
    expect(idea?.blocked ?? null, r.id).toBeNull();
    expect(idea?.quantity, r.id).toBe(r.qty);
    expect(demoPreview(idea!.id)?.gate?.verdict, `${r.id} ${idea?.symbol}`).toBe("allow"); // CR-248-4
  }
});
