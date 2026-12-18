// Acceptance tests for BZ-LIVE slice 45c through the real start-up: `main.tsx`, the demo worker and the screens
// (AC-454, 457, 461, 465). `msw/browser` is faked: starting the "worker" puts its handlers on the test server.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse, type RequestHandler } from "msw";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { killSwitchOn } from "../mocks/safety";
import { server } from "../mocks/server";
import { DISCLAIMER } from "../shared/disclaimer";

const STARTING = "Starting demo mode...";
const FAILED = "Demo mode failed to start. The app was not opened.";
const UNKNOWN_NOTE = "Unknown demo scenario: showing normal";

const h = vi.hoisted(() => ({
  setupWorker: vi.fn(),
  demoStart: vi.fn(),
  handlers: [] as unknown[],
  roots: [] as unknown[],
}));
vi.mock("msw/browser", () => ({ setupWorker: h.setupWorker }));
vi.mock("react-dom/client", async (importOriginal) => {
  const real = await importOriginal<typeof import("react-dom/client")>();
  const createRoot: typeof real.createRoot = (...args) => {
    const root = real.createRoot(...args);
    h.roots.push(root);
    return root;
  };
  return { ...real, createRoot, default: { ...real, createRoot } };
});

vi.setConfig({ testTimeout: 30_000 });

let requests: string[] = [];
const record = ({ request }: { request: Request }) => void requests.push(request.url);
const page = () => document.body.textContent ?? "";
const rootText = () => (document.getElementById("root")?.textContent ?? "").replace(/\s+/g, " ");
const settle = () => new Promise((r) => setTimeout(r, 100));
const wait = { timeout: 8_000 };

async function boot(url = "/") {
  window.history.pushState({}, "", url);
  vi.stubEnv("DEV", true);
  vi.stubEnv("VITE_DEMO", "1");
  vi.resetModules();
  await import("../main");
}
const appUp = () =>
  waitFor(() => expect(screen.getByRole("navigation", { name: "Main" })).toBeVisible(), wait);
const handlers = () => h.handlers as RequestHandler[];
/** The demo list as the fail scenario shapes it, for switching under an open screen. */
async function failFromNow() {
  const { applyScenario } = await import("./scenario");
  const { demoHandlers } = await import("./handlers");
  server.resetHandlers(...applyScenario("fail", demoHandlers));
}
const killSwitch = () => within(screen.getByRole("region", { name: "Kill switch" }));

beforeEach(() => {
  requests = [];
  h.roots.length = 0;
  h.handlers = [];
  h.demoStart.mockReset().mockImplementation(async () => server.resetHandlers(...handlers()));
  h.setupWorker.mockReset().mockImplementation((...hs: unknown[]) => {
    h.handlers = hs;
    return { start: h.demoStart, stop: vi.fn(), use: vi.fn() };
  });
  document.body.innerHTML = '<div id="root"></div>';
  server.events.on("request:start", record);
});

afterEach(async () => {
  const { act } = await import("react");
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  act(() => (h.roots as Root[]).forEach((r) => r.unmount()));
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  server.events.removeListener("request:start", record);
  document.body.innerHTML = "";
  window.history.pushState({}, "", "/");
});

describe("slice 45c start-up texts", () => {
  it("ac461 demo_start_pending_shows_starting_text: before the start is awaited, and for as long as it hangs", async () => {
    let atStart = "";
    h.demoStart.mockImplementation(() => {
      atStart = rootText();
      return new Promise<void>(() => {});
    });
    await boot();
    await vi.waitFor(() => expect(h.demoStart).toHaveBeenCalled(), wait);
    await settle();
    for (const text of [atStart, rootText()]) {
      expect(text).toContain(STARTING);
      expect(text).toContain(DISCLAIMER);
    }
    expect(document.querySelector(".shell, nav, button, select")).toBeNull();
    expect(rootText()).not.toMatch(/\d+\.\d{2}/);
    expect(requests).toEqual([]);
  });

  it("ac461 demo_start_pending_shows_starting_text: the text goes once the app is up", async () => {
    await boot();
    await appUp();
    expect(page()).not.toContain(STARTING);
    // Let the app's first reads finish, so none is recorded by the next test.
    await screen.findByText("OFF", {}, wait);
    await settle();
  });

  it.each(["start rejects", "building the worker throws"])(
    "ac461 demo_start_failure_logs_cause: %s",
    async (how) => {
      const cause = new Error("zz-cause no service worker");
      if (how === "start rejects") h.demoStart.mockRejectedValue(cause);
      else
        h.setupWorker.mockImplementation(() => {
          throw cause;
        });
      const log = vi.spyOn(console, "error").mockImplementation(() => {});
      await boot();
      await vi.waitFor(() => expect(rootText()).toContain(FAILED), wait);
      await settle();
      expect(log.mock.calls.some((args) => args.includes(cause))).toBe(true);
      expect(rootText()).toContain(DISCLAIMER);
      expect(rootText()).not.toContain(STARTING);
      expect(page()).not.toContain("zz-cause"); // the page text stays fixed
      expect(document.querySelector(".shell, nav, button, select")).toBeNull();
      expect(rootText()).not.toMatch(/\d+\.\d{2}/);
      expect(requests).toEqual([]);
    },
  );
});

describe("slice 45c scenario through start-up", () => {
  it("ac465 demo_fail_keeps_session_route: ?demo=fail reaches the worker; the screens open with unknown states", async () => {
    await boot("/?demo=fail");
    await appUp();
    expect(await screen.findByText("Could not load the overview.", {}, wait)).toBeVisible();
    expect(await screen.findByText("Alarms unknown.", {}, wait)).toBeVisible();
    expect(killSwitch().getByText("UNKNOWN")).toBeVisible();
    expect(screen.queryByText("Session ended")).toBeNull();
    expect(page()).not.toContain(UNKNOWN_NOTE);
  });

  it("ac454 demo_unknown_scenario_is_normal: the banner says so and never shows or stores the value", async () => {
    const set = vi.spyOn(Storage.prototype, "setItem");
    await boot("/?demo=zzqq-bogus");
    await appUp();
    expect(await screen.findByText(UNKNOWN_NOTE, { exact: false }, wait)).toBeVisible();
    expect(await screen.findByText("OFF", {}, wait)).toBeVisible();
    expect(document.body.innerHTML).not.toContain("zzqq");
    expect(set).not.toHaveBeenCalled();
    expect(document.cookie).not.toContain("zzqq");
  });

  it.each(["/", "/?demo=normal", "/?demo=stale"])("ac465 no unknown note for %s", async (url) => {
    await boot(url);
    await appUp();
    expect(await screen.findByText("OFF", {}, wait)).toBeVisible();
    expect(page()).not.toContain(UNKNOWN_NOTE);
  });

  it.each([
    ["/", "normal", "fail"],
    ["/?demo=fail", "fail", "slow"],
    ["/?demo=slow", "slow", "stale"],
    ["/?demo=stale", "stale", "expire"],
    ["/?demo=expire", "expire", "login"],
    ["/?demo=login", "login", "unavailable"],
    ["/?demo=unavailable", "unavailable", "normal"],
    ["/?demo=zzqq", "normal", "fail"],
  ])(
    "ac454 ac465 banner select on %s shows %s; picking %s changes ?demo= and reloads",
    async (url, shown, pick) => {
      await boot(url);
      await appUp();
      const select = await screen.findByRole<HTMLSelectElement>("combobox", {}, wait);
      expect([...select.options].map((o) => o.value).sort()).toEqual([
        "expire",
        "fail",
        "login",
        "normal",
        "slow",
        "stale",
        "unavailable",
      ]);
      expect(select.value).toBe(shown);

      // A stand-in for `location` that records any way of navigating.
      const real = window.location;
      let target = real.href;
      let loads = 0;
      const go = (to: string | URL) => {
        target = new URL(to, target).href;
        loads++;
      };
      const fake = {
        origin: real.origin,
        protocol: real.protocol,
        host: real.host,
        hostname: real.hostname,
        port: real.port,
        get pathname() {
          return new URL(target).pathname;
        },
        get hash() {
          return new URL(target).hash;
        },
        get href() {
          return target;
        },
        set href(v: string) {
          go(v);
        },
        get search() {
          return new URL(target).search;
        },
        set search(v: string) {
          const u = new URL(target);
          u.search = v;
          go(u);
        },
        assign: go,
        replace: go,
        reload: () => {
          loads++;
        },
        toString: () => target,
      };
      for (const name of ["pushState", "replaceState"] as const) {
        const original = window.history[name].bind(window.history);
        vi.spyOn(window.history, name).mockImplementation((s, t, u) => {
          if (u != null) target = new URL(u, target).href;
          original(s, t, u);
        });
      }
      const set = vi.spyOn(Storage.prototype, "setItem");
      vi.stubGlobal("location", fake);
      await userEvent.setup().selectOptions(select, pick);
      await settle();

      expect(loads, "the page is loaded again").toBeGreaterThanOrEqual(1);
      const demo = new URL(target).searchParams.getAll("demo");
      if (pick === "normal") expect(["", "normal"]).toContain(demo.join(","));
      else expect(demo).toEqual([pick]);
      expect(set).not.toHaveBeenCalled();
    },
  );
});

describe("slice 45c actions under fail and slow", () => {
  it("ac457 demo_fail_scenario_shows_unknown_state: Approve", async () => {
    await boot("/ideas");
    await appUp();
    const user = userEvent.setup();
    await user.click(
      (await screen.findAllByRole("button", { name: "Review paper order" }, wait))[0]!,
    );
    const approve = await screen.findByRole("button", { name: "Approve paper order" }, wait);
    await waitFor(() => expect(approve).toBeEnabled(), wait);
    await failFromNow();
    await user.click(approve);
    expect(
      await screen.findByText(/Could not confirm the result of an earlier attempt/, {}, wait),
    ).toBeVisible();
    expect(page()).not.toContain("Paper order recorded");
  });

  it("ac457 demo_fail_scenario_shows_unknown_state: Engage", async () => {
    await boot("/?demo=fail");
    await appUp();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Engage kill switch" }, wait));
    await user.click(await screen.findByRole("button", { name: "Engage now" }, wait));
    expect(await screen.findByText(/Engage(:| failed)/, {}, wait)).toBeVisible();
    expect(killSwitch().getByText("UNKNOWN")).toBeVisible();
    expect(killSwitch().queryByText("OFF")).toBeNull();
    expect(screen.queryByRole("button", { name: "Release..." })).toBeNull();
  });

  it("ac457 demo_fail_scenario_shows_unknown_state: Release", async () => {
    h.demoStart.mockImplementation(async () =>
      server.resetHandlers(
        http.get("/api/v1/killswitch", () => HttpResponse.json(killSwitchOn)),
        ...handlers(),
      ),
    );
    await boot();
    await appUp();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Release..." }, wait));
    await user.type(screen.getByLabelText("Release phrase"), "any phrase");
    await failFromNow();
    await user.click(screen.getByRole("button", { name: "Confirm release" }));
    expect(await screen.findByText(/Release(:| failed)/, {}, wait)).toBeVisible();
    await waitFor(() => expect(killSwitch().getByText("UNKNOWN")).toBeVisible(), wait);
    expect(killSwitch().queryByText("OFF")).toBeNull();
  });

  it("ac457 slow: Engage stays disabled and the state unconfirmed while the answer is late", async () => {
    await boot("/?demo=slow");
    await appUp();
    const engage = await screen.findByRole("button", { name: "Engage kill switch" }, wait);
    expect(killSwitch().getByText("UNKNOWN")).toBeVisible();
    const user = userEvent.setup();
    await user.click(engage);
    await user.click(await screen.findByRole("button", { name: "Engage now" }, wait));
    await settle();
    expect(engage).toBeDisabled();
    expect(screen.getByText("Sending your request. The state is not confirmed yet.")).toBeVisible();
  });

  it("ac457 slow: no Approve before the preview arrives, and no second click while the approval is late", async () => {
    await boot("/ideas?demo=slow");
    await appUp();
    const user = userEvent.setup();
    await user.click(
      (await screen.findAllByRole("button", { name: "Review paper order" }, wait))[0]!,
    );
    expect(await screen.findByText("Loading order details...", {}, wait)).toBeVisible();
    expect(screen.queryByRole("button", { name: "Approve paper order" })).toBeNull();
    const approve = await screen.findByRole("button", { name: "Approve paper order" }, wait);
    await waitFor(() => expect(approve).toBeEnabled(), wait);
    await user.click(approve);
    await settle();
    expect(approve).toBeDisabled();
    expect(page()).not.toContain("Paper order recorded");
  });

  it("ac454 expire: the review dialog's own expiry disables Approve about 15 s after the preview", async () => {
    await boot("/ideas?demo=expire");
    await appUp();
    const user = userEvent.setup();
    await user.click(
      (await screen.findAllByRole("button", { name: "Review paper order" }, wait))[0]!,
    );
    const approve = await screen.findByRole("button", { name: "Approve paper order" }, wait);
    await waitFor(() => expect(approve).toBeEnabled(), wait);
    expect(
      await screen.findByText(/These figures have expired/, {}, { timeout: 18_000 }),
    ).toBeVisible();
    expect(approve).toBeDisabled();
  });
});
