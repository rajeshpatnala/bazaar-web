// Guard tests for the demo scenarios; the acceptance tests cover the rest.
import { http, HttpResponse, type RequestHandler } from "msw";
import { describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";
import { applyScenario, parseScenario, SCENARIOS } from "./scenario";

const fail = (list: RequestHandler[] = demoHandlers) =>
  server.resetHandlers(...applyScenario("fail", list));
const call = (path: string, method = "GET") => fetch(new URL(path, location.origin), { method });

describe("demo_scenario_parse_is_exact", () => {
  it.each(SCENARIOS)("%s", (s) => {
    expect(parseScenario(`?x=1&demo=${s}`)).toEqual({ scenario: s, unknown: false });
  });
  it.each([
    "?demo=",
    "?demo",
    "?demo=FAIL",
    "?demo=fail%20",
    "?demo=+fail",
    "?demo=failx",
    "?demo=fail,slow",
    "?demo=fail&demo=fail",
    "?demo=slow&demo=",
    "?demo=toString",
    "?demo=<img src=x>",
  ])("%s is normal and flagged", (search) => {
    expect(parseScenario(search)).toEqual({ scenario: "normal", unknown: true });
  });
});

it("fail runs no resolver, so a refused write changes nothing", async () => {
  const write = vi.fn(() => HttpResponse.json({}));
  fail([http.post("/api/v1/thing", write)]);
  expect((await call("/api/v1/thing", "POST")).status).toBe(503);
  expect(write).not.toHaveBeenCalled();
});

it("demo_fail_keeps_session_route", async () => {
  fail();
  const res = await call("/api/v1/auth/me");
  expect(res.status).toBe(200);
  expect(await res.json()).toMatchObject({ mode: "paper" });
});

it("demo_stale_preview_is_blocked", async () => {
  server.resetHandlers(...demoHandlers);
  const delayed = await (await call("/api/v1/ideas/demo-hdfcbank/paper-preview", "POST")).json();
  expect(delayed.gate.reasons).toEqual([expect.stringMatching(/G15.*data is delayed/)]);
  server.resetHandlers(...applyScenario("stale", demoHandlers));
  const { ideas } = await (await call("/api/v1/ideas")).json();
  expect(ideas.length).toBeGreaterThan(0);
  // Allowed, low-evidence and delayed ideas alike.
  for (const { id } of (ideas as { id: string; blocked?: unknown }[]).filter((i) => !i.blocked)) {
    const { gate } = await (await call(`/api/v1/ideas/${id}/paper-preview`, "POST")).json();
    expect(gate, id).toEqual({ verdict: "block", reasons: delayed.gate.reasons });
  }
});

it("demo_expire_each_preview_answer_gets_own_window: the same preview read again 60 s later gets a fresh 15 s", async () => {
  vi.useFakeTimers({ toFake: ["Date"], now: 0 });
  try {
    server.resetHandlers(...applyScenario("expire", demoHandlers));
    const expiry = async () => {
      const res = await call("/api/v1/ideas/demo-reliance/paper-preview", "POST");
      return Date.parse((await res.json()).expires_at);
    };
    expect(await expiry()).toBe(15_000);
    vi.setSystemTime(60_000);
    expect(await expiry()).toBe(75_000);
  } finally {
    vi.useRealTimers();
  }
});

it("demo_login_scenario_states: ideas unavailable, day_pnl unknown, other routes as normal", async () => {
  server.resetHandlers(...applyScenario("login", demoHandlers));
  expect(await (await call("/api/v1/ideas")).json()).toMatchObject({
    ideas: [],
    unavailable: {
      code: "kite_login_required",
      reason: "In this invented example, the daily broker login has ended.",
    },
  });
  expect(await (await call("/api/v1/overview")).json()).toMatchObject({
    day_pnl: null,
    capital: "100000.00",
    unknown_reasons: { day_pnl: "In this invented example, prices need today's broker login." },
  });
  expect((await call("/api/v1/killswitch")).status).toBe(200);
  expect((await call("/api/v1/nope")).status).toBe(501);
});

it("demo_unavailable_scenario_state: ideas say no scan, the overview is normal", async () => {
  server.resetHandlers(...applyScenario("unavailable", demoHandlers));
  expect(await (await call("/api/v1/ideas")).json()).toMatchObject({
    ideas: [],
    unavailable: {
      code: "no_scan",
      reason: "In this invented example, no scan has finished yet today.",
    },
  });
  expect((await (await call("/api/v1/overview")).json()).day_pnl).toBe("-420.00");
});
