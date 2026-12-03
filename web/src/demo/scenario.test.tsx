import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse, type RequestHandler } from "msw";
import { afterEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { demoHandlers } from "./handlers";
import { applyScenario, parseScenario, SCENARIOS, switchScenario, type Scenario } from "./scenario";

const use = (scenario: Scenario, list: RequestHandler[] = demoHandlers) =>
  server.resetHandlers(...applyScenario(scenario, list));
const call = (path: string, method = "GET") => fetch(new URL(path, location.origin), { method });
const body = async (path: string, method = "GET") => (await call(path, method)).json();
const freeze = () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2031-03-04T05:06:07.000Z"));
};

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  window.history.replaceState(null, "", "/");
});

describe("demo_scenario_parse_is_exact", () => {
  it.each(SCENARIOS)("%s", (s) => {
    expect(parseScenario(`?x=1&demo=${s}`)).toEqual({ scenario: s, unknown: false });
  });
  it("no parameter is normal and not flagged", () => {
    expect(parseScenario("")).toEqual({ scenario: "normal", unknown: false });
    expect(parseScenario("?other=fail")).toEqual({ scenario: "normal", unknown: false });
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

describe("demo_scenarios_shape_responses", () => {
  it("normal is the list itself", () => {
    expect(applyScenario("normal", demoHandlers)).toBe(demoHandlers);
  });

  it("slow holds an answer for 3 s", { timeout: 10_000 }, async () => {
    use("slow");
    const from = Date.now();
    expect((await call("/api/v1/ideas")).status).toBe(200);
    const took = Date.now() - from;
    expect(took).toBeGreaterThanOrEqual(2_950);
    expect(took).toBeLessThan(5_000);
  });

  it.each([
    ["GET", "/api/v1/status"],
    ["GET", "/api/v1/ideas"],
    ["GET", "/api/v1/killswitch"],
    ["POST", "/api/v1/ideas/idea-1/paper-preview"],
    ["POST", "/api/v1/approvals/appr-1/approve"],
    ["POST", "/api/v1/killswitch/engage"],
    ["POST", "/api/v1/killswitch/release"],
  ])("fail answers %s %s with a 503 problem", async (method, path) => {
    use("fail");
    const res = await call(path, method);
    expect(res.status).toBe(503);
    expect(res.headers.get("content-type")).toContain("application/problem+json");
    expect(await res.json()).toMatchObject({ status: 503, code: "demo_unavailable" });
  });

  it("fail runs no resolver, so a refused write changes nothing", async () => {
    const write = vi.fn(() => HttpResponse.json({}));
    use("fail", [http.post("/api/v1/thing", write)]);
    expect((await call("/api/v1/thing", "POST")).status).toBe(503);
    expect(write).not.toHaveBeenCalled();
  });

  it("stale makes every as_of 20 minutes old and data delayed", async () => {
    freeze();
    use("stale");
    const old = "2031-03-04T04:46:07.000Z";
    expect(await body("/api/v1/overview")).toMatchObject({ as_of: old, data_delayed: true });
    const ideas = await body("/api/v1/ideas");
    expect(ideas.as_of).toBe(old);
    expect(ideas.ideas.map((i: { data_delayed: boolean }) => i.data_delayed)).toEqual([true, true]);
    const preview = await body("/api/v1/ideas/idea-1/paper-preview", "POST");
    expect(preview.as_of).toBe(old);
    expect(preview).not.toHaveProperty("data_delayed");
    expect(await body("/api/v1/killswitch")).not.toHaveProperty("as_of");
  });

  it("expire sets the expiry 15 s after the current time and nothing else", async () => {
    freeze();
    use("expire");
    const preview = await body("/api/v1/ideas/idea-1/paper-preview", "POST");
    expect(preview.expires_at).toBe("2031-03-04T05:06:22.000Z");
    expect(preview.as_of).toBe("2026-11-19T10:00:00+05:30");
    expect(await body("/api/v1/overview")).not.toHaveProperty("expires_at");
  });
});

it("demo_fail_keeps_session_route", async () => {
  use("fail");
  const res = await call("/api/v1/auth/me");
  expect(res.status).toBe(200);
  expect(await res.json()).toMatchObject({ mode: "paper" });
});

describe("demo_scenarios_cover_later_bodies", () => {
  const later = [
    http.get("/api/v1/approvals", () =>
      HttpResponse.json(
        {
          approvals: [
            { expires_at: "2000-01-01T00:00:00Z", deep: { as_of: "x", data_delayed: false } },
          ],
        },
        { status: 201 },
      ),
    ),
    ...demoHandlers,
  ];
  it("expire and stale reach nested fields of a handler the list gained later", async () => {
    freeze();
    use("expire", later);
    const res = await call("/api/v1/approvals");
    expect(res.status).toBe(201);
    expect((await res.json()).approvals[0].expires_at).toBe("2031-03-04T05:06:22.000Z");
    use("stale", later);
    expect((await body("/api/v1/approvals")).approvals[0].deep).toEqual({
      as_of: "2031-03-04T04:46:07.000Z",
      data_delayed: true,
    });
  });
  it("fail covers it too", async () => {
    use("fail", later);
    expect((await call("/api/v1/approvals")).status).toBe(503);
  });
});

describe("demo_unknown_route_501_in_every_scenario", () => {
  it.each(SCENARIOS)("%s", { timeout: 20_000 }, async (s) => {
    use(s);
    for (const [method, path] of [
      ["GET", "/api/v1/nope"],
      ["DELETE", "/api/v1/killswitch"],
      ["GET", "/auth/unknown"],
    ] as const) {
      const res = await call(path, method);
      expect(res.status, path).toBe(501);
      expect((await res.json()).code, path).toBe("not_in_demo");
    }
  });
});

it("demo_fail_scenario_shows_unknown_state", async () => {
  use("fail");
  renderApp({ route: "/ideas" });
  expect(await screen.findByText(/Cannot confirm the state/)).toBeVisible();
  expect(screen.queryByRole("button", { name: "Release..." })).toBeNull();
  expect(screen.queryByRole("button", { name: "Review paper order" })).toBeNull();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Engage kill switch" }));
  await user.click(await screen.findByRole("button", { name: "Engage now" }));
  expect(await screen.findByText(/Engage failed\. Demo scenario/)).toBeVisible();
  expect(screen.getByText(/Cannot confirm the state/)).toBeVisible();
});

it("switchScenario puts one demo value in the URL, then reloads", () => {
  const reload = vi.fn();
  const replaceState = vi.fn();
  const location = {
    href: "http://localhost/ideas?demo=x&demo=y&a=1",
    reload,
  } as unknown as Location;
  switchScenario("stale", {
    location,
    history: { state: null, replaceState } as unknown as History,
  });
  expect(String(replaceState.mock.calls[0]![2])).toBe("http://localhost/ideas?demo=stale&a=1");
  expect(reload).toHaveBeenCalledOnce();
  expect(replaceState.mock.invocationCallOrder[0]!).toBeLessThan(
    reload.mock.invocationCallOrder[0]!,
  );
});

async function banner(search: string) {
  window.history.replaceState(null, "", `/${search}`);
  vi.resetModules();
  const { DemoBanner } = await import("./DemoBanner");
  return render(<DemoBanner />);
}

describe("demo_unknown_scenario_is_normal", () => {
  it("says so without showing or storing the value", async () => {
    const view = await banner("?demo=%3Cb%3Ezzz");
    expect(screen.getByText("Unknown demo scenario: showing normal")).toBeVisible();
    expect(screen.getByRole("combobox", { name: "Demo scenario" })).toHaveValue("normal");
    expect(view.container.innerHTML).not.toContain("zzz");
    expect(localStorage.length + sessionStorage.length).toBe(0);
  });
  it("shows no note for a listed value", async () => {
    await banner("?demo=stale");
    expect(screen.getByRole("combobox")).toHaveValue("stale");
    expect(screen.queryByText(/Unknown demo scenario/)).toBeNull();
  });
  it("the select changes ?demo=", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {}); // jsdom cannot reload
    await banner("");
    await userEvent.setup().selectOptions(screen.getByRole("combobox"), "fail");
    expect(window.location.search).toBe("?demo=fail");
  });
});

it("the worker starts with the scenario of the URL at start, kept after the query is gone", async () => {
  window.history.replaceState(null, "", "/?demo=fail");
  vi.resetModules();
  const setup = vi.fn<(...handlers: RequestHandler[]) => { start: () => void }>(() => ({
    start: vi.fn(),
  }));
  vi.doMock("msw/browser", () => ({ setupWorker: setup }));
  const { startDemoWorker } = await import("./worker");
  await startDemoWorker();
  window.history.replaceState(null, "", "/ideas");
  const { activeScenario } = await import("./scenario");
  expect(activeScenario().scenario).toBe("fail");
  server.resetHandlers(...setup.mock.calls[0]!);
  expect((await call("/api/v1/ideas")).status).toBe(503);
  vi.doUnmock("msw/browser");
});
