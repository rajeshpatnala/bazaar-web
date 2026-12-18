// Acceptance tests for BZ-LIVE slice 35a on demo data (AC-356, 357, 358): the blocked TCS idea, the `login` and
// `unavailable` scenarios, the money walker and claim check over their bodies, and the screens they feed.
// Every UI wait targets text only the awaited state renders, never "DEMO" (AC-358).
import { screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { DISCLAIMER } from "../shared/disclaimer";
import { allBodies, claimProblems, moneyProblems, texts } from "./test/checkers";
import { call, get, type Json, loadDemo, NOW } from "./test/demo";
import { card, openDemo, text } from "./test/screens";

vi.setConfig({ testTimeout: 30_000 });

const MONEY = /^-?\d+\.\d{2}$/;
/** The login screen comes with slice 39: nothing offers to log in yet. */
const noLogInControl = () => {
  const main = within(screen.getByRole("main"));
  expect(main.queryByRole("link", { name: /log ?in|kite/i })).toBeNull();
  expect(main.queryByRole("button", { name: /log ?in|kite/i })).toBeNull();
};

const USE = async (scenario: string) => {
  const { demoHandlers } = await import("./handlers");
  const { applyScenario } = await import("./scenario");
  server.resetHandlers(...applyScenario(scenario as never, demoHandlers));
};
const TCS_REASON =
  "In this invented example, the company reports results today, so new entries are blocked.";
const LOGIN_REASON = "In this invented example, the daily broker login has ended.";
const PNL_REASON = "In this invented example, prices need today's broker login.";
const NO_SCAN_REASON = "In this invented example, no scan has finished yet today.";

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  await loadDemo();
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllEnvs();
});

describe("slice 35a demo data (AC-356)", () => {
  it("ac356 demo_blocked_idea_unsized: the sixth idea is demo-tcs, blocked, unsized, with fixed price levels", async () => {
    const { ideas } = await get("/api/v1/ideas");
    expect(ideas).toHaveLength(6);
    const tcs = ideas.find((i: Json) => i.id === "demo-tcs");
    expect(tcs).toMatchObject({
      symbol: "TCS",
      side: "buy",
      quantity: null,
      max_loss: null,
      blocked: { rule: "G07", reason: TCS_REASON },
    });
    for (const k of ["entry", "stop", "target"]) expect(tcs[k], k).toMatch(MONEY);
    // Only TCS is blocked; the other five keep no size problem.
    expect(ideas.filter((i: Json) => i.blocked).map((i: Json) => i.id)).toEqual(["demo-tcs"]);
    for (const i of ideas.filter((x: Json) => x.id !== "demo-tcs")) {
      expect(Number.isInteger(i.quantity) && i.quantity >= 1, i.id).toBe(true);
      expect(i.max_loss, i.id).toMatch(MONEY);
    }
    const overview = await get("/api/v1/overview");
    expect(overview.ideas_today).toBe(ideas.length);
    expect(ideas).toHaveLength(6);
    for (const k of ["capital", "day_pnl"]) expect(overview[k], k).toMatch(MONEY);
  });

  it("ac356 demo_blocked_idea_unsized: its paper-preview is a 404 not_found Problem with its own detail", async () => {
    const res = await fetch(new URL("/api/v1/ideas/demo-tcs/paper-preview", location.origin), {
      method: "POST",
    });
    expect(res.status).toBe(404);
    expect(res.headers.get("content-type")).toContain("application/problem+json");
    expect(await res.json()).toMatchObject({
      status: 404,
      code: "not_found",
      detail: "This demo idea is blocked, so there is nothing to review.",
    });
  });

  it("ac356 demo_blocked_idea_unsized: the normal overview keeps every figure known", async () => {
    const o = await get("/api/v1/overview");
    expect(o.capital).toMatch(MONEY);
    expect(o.day_pnl).toMatch(MONEY);
    expect(o.unknown_reasons ?? {}).toEqual({});
  });

  it("ac356 demo_login_scenario_states: ideas unavailable with the login code and no cards", async () => {
    await USE("login");
    const body = await get("/api/v1/ideas");
    expect(body.ideas).toEqual([]);
    expect(body.unavailable).toEqual({ code: "kite_login_required", reason: LOGIN_REASON });
    expect(typeof body.as_of).toBe("string");
  });

  it("ac356 demo_login_scenario_states: overview day P&L unknown with its reason, every other figure as normal", async () => {
    const normal = await get("/api/v1/overview");
    await USE("login");
    const o = await get("/api/v1/overview");
    expect(o.day_pnl).toBeNull();
    expect(o.unknown_reasons).toEqual({ day_pnl: PNL_REASON });
    const others = (body: object) =>
      Object.fromEntries(
        Object.entries(body).filter(([k]) => k !== "day_pnl" && k !== "unknown_reasons"),
      );
    expect(others(o)).toEqual(others(normal));
  });

  it("ac356 demo_unavailable_scenario_state: ideas unavailable with code no_scan; overview as normal", async () => {
    const normal = await get("/api/v1/overview");
    await USE("unavailable");
    const body = await get("/api/v1/ideas");
    expect(body.ideas).toEqual([]);
    expect(body.unavailable).toEqual({ code: "no_scan", reason: NO_SCAN_REASON });
    expect(await get("/api/v1/overview")).toEqual(normal);
  });

  it.each(["login", "unavailable"])(
    "ac356 demo_%s_scenario_states: every other route answers as normal and the 501 catch-all stays",
    async (s) => {
      const routes = [
        "/api/v1/status",
        "/api/v1/approvals",
        "/api/v1/killswitch",
        "/api/v1/alarms",
        "/api/v1/auth/me",
      ];
      const plain = await Promise.all(routes.map((r) => get(r)));
      const plainPreview = await call("POST", "/api/v1/ideas/demo-reliance/paper-preview");
      await USE(s);
      expect(await Promise.all(routes.map((r) => get(r)))).toEqual(plain);
      const preview = await call("POST", "/api/v1/ideas/demo-reliance/paper-preview");
      expect(preview.status).toBe(200);
      expect(preview.body.order).toEqual(plainPreview.body.order);
      expect((await call("GET", "/api/v1/nope")).status).toBe(501);
      // These scenarios rewrite no time or expiry: the status clock is the same.
      expect((await get("/api/v1/status")).server_time).toBe(plain[0].server_time);
    },
  );

  it.each(["normal", "login", "unavailable"])(
    "ac464 demo_money_walker_covers_every_body: scenario %s bodies pass the walker and the claim check",
    async (s) => {
      if (s !== "normal") await USE(s);
      const bodies = { ideas: await get("/api/v1/ideas"), overview: await get("/api/v1/overview") };
      for (const [name, b] of Object.entries(bodies)) {
        expect(moneyProblems(b), `${s} ${name}`).toEqual([]);
        expect(claimProblems(b), `${s} ${name}`).toEqual([]);
        expect(
          texts(b).filter((t) => /(https?|wss?):\/\/|^\/\//i.test(t)),
          `${s} ${name}`,
        ).toEqual([]);
      }
      if (s === "normal")
        for (const [n, b] of Object.entries(await allBodies()))
          expect(moneyProblems(b), n).toEqual([]);
    },
  );

  it("ac464 demo_money_walker_covers_every_body: guard proof, only an explained null passes", () => {
    expect(moneyProblems({ ideas: [{ entry: 2850 }] })).not.toEqual([]);
    expect(moneyProblems({ ideas: [{ max_loss: "10" }] })).not.toEqual([]);
    expect(moneyProblems({ day_pnl: 0 })).not.toEqual([]);
    expect(moneyProblems({ day_pnl: null })).not.toEqual([]);
    expect(moneyProblems({ capital: null, unknown_reasons: { day_pnl: "Why." } })).not.toEqual([]);
    expect(moneyProblems({ day_pnl: null, unknown_reasons: { day_pnl: "" } })).not.toEqual([]);
    expect(moneyProblems({ ideas: [{ max_loss: null, blocked: null }] })).not.toEqual([]);
    expect(moneyProblems({ ideas: [{ entry: null, blocked: { rule: "G07" } }] })).not.toEqual([]);
    expect(
      moneyProblems({
        day_pnl: null,
        unknown_reasons: { day_pnl: "Why." },
        ideas: [{ quantity: null, max_loss: null, blocked: { rule: "G07" } }],
      }),
    ).toEqual([]);
  });

  it("ac357 the new demo texts use no certainty word and call nothing a result or advice", async () => {
    const { ideas } = await get("/api/v1/ideas"); // the normal list, read before a scenario replaces the handlers
    for (const s of ["login", "unavailable"]) {
      await USE(s);
      expect(claimProblems(await get("/api/v1/ideas")), s).toEqual([]);
      expect(claimProblems(await get("/api/v1/overview")), s).toEqual([]);
    }
    const withLine = JSON.parse(JSON.stringify({ ideas }));
    withLine.ideas[0].blocked = { rule: "G07", reason: "This is guaranteed." };
    expect(claimProblems(withLine)).not.toEqual([]); // guard proof
  });
});

const SCENARIO_NAMES = ["normal", "stale", "expire", "login", "unavailable"];
const BLOCKED_DETAIL = "This demo idea is blocked, so there is nothing to review.";

describe("slice 35a2 reviewers' lines (AC-356)", () => {
  it.each(SCENARIO_NAMES)(
    "ac356 demo_blocked_idea_unsized: in %s the TCS preview is refused as blocked, an unknown id as unknown",
    async (s) => {
      if (s !== "normal") await USE(s);
      const refused: [string, string][] = [
        ["demo-tcs", BLOCKED_DETAIL],
        ["demo-zq7731", "There is no such demo idea."],
      ];
      for (const [id, detail] of refused) {
        const { status, body } = await call("POST", `/api/v1/ideas/${id}/paper-preview`);
        expect(status, id).toBe(404);
        // `status` in a Problem body is the HTTP code; code and detail name the rule that refused.
        expect(body, id).toMatchObject({ status: 404, code: "not_found", detail });
        for (const k of ["order", "quantity", "max_loss", "approval_id", "gate"])
          expect(body, `${id} ${k}`).not.toHaveProperty(k);
        expect(JSON.stringify(body), id).not.toContain("zq7731");
      }
    },
  );

  it("ac356 demo_blocked_idea_unsized: no approvals row names TCS", async () => {
    const { approvals } = await get("/api/v1/approvals");
    expect(approvals.length).toBeGreaterThan(0);
    expect(approvals.map((a: Json) => a.symbol)).not.toContain("TCS");
  });

  it.each(["login", "unavailable"])(
    "ac356 ac465 demo_scenarios_rewrite_nothing_else: %s replaces only its named reads",
    async (s) => {
      const read = async () => {
        const out: Record<string, unknown> = {};
        for (const path of ["auth/me", "status", "approvals", "killswitch", "alarms"])
          out[path] = await get(`/api/v1/${path}`);
        for (const id of ["demo-reliance", "demo-hdfcbank", "demo-infy"])
          out[id] = await call("POST", `/api/v1/ideas/${id}/paper-preview`);
        out.engage = await call("POST", "/api/v1/killswitch/engage", { reason: "" });
        out.engaged = await get("/api/v1/killswitch");
        if (s === "unavailable") out.overview = await get("/api/v1/overview");
        return out;
      };
      const plain = await read();
      await loadDemo(); // fresh state: the kill switch is off again
      await USE(s);
      const setItem = vi.spyOn(Storage.prototype, "setItem");
      const cookie = document.cookie;
      expect(await read()).toEqual(plain);
      for (const [method, path] of [
        ["GET", "/api/v1/nope"],
        ["POST", "/api/v1/ideas"],
        ["GET", "/auth/x"],
      ] as const) {
        const { status, body } = await call(method, path);
        expect(status, `${method} ${path}`).toBe(501);
        expect(body.code, `${method} ${path}`).toBe("not_in_demo");
      }
      await get("/api/v1/ideas");
      await get("/api/v1/overview");
      expect(setItem).not.toHaveBeenCalled();
      expect(document.cookie).toBe(cookie);
      setItem.mockRestore();
    },
  );

  it("ac356 the new bodies pass the screens' own shape checks", async () => {
    for (const s of ["login", "unavailable"]) {
      await USE(s);
      const { parseIdeas } = await import("../features/ideas/queries");
      const { overviewQuery } = await import("../features/overview/queries");
      expect(parseIdeas(await get("/api/v1/ideas")).ideas, s).toEqual([]);
      const overview = await get("/api/v1/overview");
      await expect((overviewQuery.queryFn as () => Promise<unknown>)()).resolves.toEqual(overview);
    }
  });

  it("ac356 ac465 demo_scenario_parse_is_exact: the two new names match exactly or not at all", async () => {
    const { parseScenario } = await import("./scenarioChoice");
    for (const s of ["login", "unavailable"])
      expect(parseScenario(`?demo=${s}`)).toEqual({ scenario: s, unknown: false });
    for (const q of ["LOGIN", "login%20", "unavailable2", "login&demo=login", "unavailable&demo="])
      expect(parseScenario(`?demo=${q}`), q).toStrictEqual({ scenario: "normal", unknown: true });
  });

  it("ac452 scenarioChoice.ts keeps no import of any kind", async () => {
    const { readFileSync } = await import("node:fs");
    const source = readFileSync("src/demo/scenarioChoice.ts", "utf8");
    expect(source).not.toMatch(/^\s*import\b|^\s*export\s[^=;]*\sfrom\s/m);
  });
});

describe("slice 35a demo screens", () => {
  it("ac356 demo_blocked_idea_unsized: TCS shows Blocked with its reason and rule, no size, no Review", async () => {
    await openDemo("/ideas");
    expect(await screen.findByText("Blocked", undefined, { timeout: 5_000 })).toBeVisible();
    const tcs = await card("TCS");
    expect(text(tcs)).toContain(`${TCS_REASON} (rule G07)`);
    expect(within(tcs).queryByText("Quantity")).toBeNull();
    expect(within(tcs).queryByText("Max loss")).toBeNull();
    expect(within(tcs).queryByRole("button", { name: /Review/ })).toBeNull();
    expect(screen.getAllByRole("button", { name: "Review paper order" })).toHaveLength(5);
  });

  it("ac356 demo_login_scenario_states: the ideas screen says login required, the overview says Unknown with why", async () => {
    await USE("login");
    const { renderApp } = await import("../test/render");
    const first = renderApp({ route: "/ideas" });
    expect(
      await screen.findByRole("heading", { name: "Login required" }, { timeout: 5_000 }),
    ).toBeVisible();
    expect(screen.getByText(/Log in to Kite again to see today's ideas\./)).toBeVisible();
    expect(screen.getByText(new RegExp(LOGIN_REASON))).toBeVisible();
    expect(screen.queryByRole("button", { name: "Review paper order" })).toBeNull();
    noLogInControl();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
    first.unmount();
    renderApp({ route: "/" });
    expect(await screen.findByText("Unknown", undefined, { timeout: 5_000 })).toBeVisible();
    expect(screen.getByText(new RegExp(PNL_REASON))).toBeVisible();
    noLogInControl();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
  });

  it("ac356 demo_unavailable_scenario_state: the ideas screen says not available, with the reason and no cards", async () => {
    await USE("unavailable");
    const { renderApp } = await import("../test/render");
    renderApp({ route: "/ideas" });
    expect(
      await screen.findByRole(
        "heading",
        { name: "Ideas are not available right now" },
        { timeout: 5_000 },
      ),
    ).toBeVisible();
    expect(screen.getByText(new RegExp(NO_SCAN_REASON))).toBeVisible();
    expect(screen.queryByRole("heading", { level: 3 })).toBeNull();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
  });
});

describe("slice 35a2 wording, disclaimer and record (AC-357)", () => {
  it.each([
    ["normal", "/ideas", "Blocked"],
    ["login", "/ideas", "Login required"],
    ["login", "/", "Unknown"],
    ["unavailable", "/ideas", "Ideas are not available right now"],
  ])("ac357 new_states_keep_disclaimer: %s on %s (%s)", async (s, route, state) => {
    await USE(s);
    const { renderApp } = await import("../test/render");
    renderApp({ route });
    expect(await screen.findByText(state, undefined, { timeout: 5_000 })).toBeVisible();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
    expect(screen.getByRole("main").textContent).not.toMatch(/guarant|\bsure\b|risk[\s-]*free/i);
  });

  it("ac357 the F13 record covers the unknown figure, its provisional fields and the two new scenarios", async () => {
    const { readFileSync } = await import("node:fs");
    const doc = readFileSync("../docs/features/F13-ui.md", "utf8");
    const section = (title: string) =>
      doc
        .split(/^## /m)
        .filter((p) => p.startsWith(title))
        .join("\n");
    const states = section("Screen states");
    for (const said of [
      /blocked/i,
      /unavailable/i,
      /login required/i,
      /stale|delayed/i,
      /unknown/i,
      /unknown_reasons/,
    ])
      expect(states).toMatch(said);
    expect(states).not.toMatch(/Still to come \(35a2\)/);
    const demo = section("Demo mode scenarios");
    for (const name of ["`login`", "`unavailable`"]) expect(demo).toContain(name);
  });
});
