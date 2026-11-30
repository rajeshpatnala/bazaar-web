// Acceptance tests for BZ-LIVE slice 45b: the demo approve answer (AC-462).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { approvalFixture, ordersHandlers } from "../mocks/orders";
import { server } from "../mocks/server";
import { call, get, type Json, loadDemo, NOW } from "./test/demo";

const DEMO_APPROVE = { status: "rejected", message: "Demo only: nothing was sent or recorded." };

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  await loadDemo();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("slice 45b demo approve", () => {
  const approve = (id: string) => call("POST", `/api/v1/approvals/${id}/approve`, { version: 1 });

  it("ac462 demo_approve_says_nothing_recorded: same answer in every state", async () => {
    const { approvals } = await get("/api/v1/approvals");
    const ids: string[] = ["appr-1", "unknown-id", ...approvals.map((a: Json) => a.id)];
    const check = async (state: string) => {
      for (const id of ids) {
        for (const attempt of [1, 2]) {
          expect(await approve(id), `${state} ${id} attempt ${attempt}`).toEqual({
            status: 200,
            body: DEMO_APPROVE,
          });
        }
      }
    };
    await check("released");
    expect((await call("POST", "/api/v1/killswitch/engage", { reason: "stop" })).status).toBe(200);
    await check("engaged");
    vi.setSystemTime(NOW + 86_400_000); // far past every expiry
    await check("expired");
  });

  it("ac462 demo_approve_leaves_list_unchanged", async () => {
    const before = await get("/api/v1/approvals");
    expect(before.approvals.length).toBeGreaterThanOrEqual(2);
    for (const a of before.approvals) expect((await approve(a.id)).body).toEqual(DEMO_APPROVE);
    await approve("appr-1");
    expect(await get("/api/v1/approvals")).toEqual(before);
  });

  it("ac462 the shared order mocks still answer paper_filled", async () => {
    await approve("appr-1");
    expect(approvalFixture.status).toBe("paper_filled");
    server.resetHandlers(...ordersHandlers);
    expect((await approve("appr-1")).body).toEqual(approvalFixture);
  });
});
