import { afterEach, describe, expect, it, vi } from "vitest";
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { delay, http, HttpResponse } from "msw";
import { setCsrfToken } from "../../api/client";
import { keys } from "../../api/keys";
import { DISCLAIMER } from "../../shared/disclaimer";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";

const URL = "/api/v1/alarms";

afterEach(() => {
  vi.restoreAllMocks();
  setCsrfToken(null);
  vi.useRealTimers();
});

describe("alarms banner", () => {
  const alarm = {
    code: "square_off_blocked",
    message: "<b>Square-off</b> is blocked",
    since: "2026-11-19T04:30:00Z",
  };
  const alarms = (body: object) =>
    server.use(http.get("/api/v1/alarms", () => HttpResponse.json(body)));

  it("says it is checking until the first answer, then shows nothing for an empty list", async () => {
    let answer!: () => void;
    const gate = new Promise<void>((r) => (answer = r));
    server.use(
      http.get("/api/v1/alarms", async () => {
        await gate;
        return HttpResponse.json([]);
      }),
    );
    renderApp();
    const checking = await screen.findByText("Checking alarms...");
    expect(checking).toHaveAttribute("role", "status");
    expect(checking).toHaveClass("safety-alarm-checking");
    answer();
    await waitFor(() => expect(screen.queryByText(/alarm/i)).toBeNull());
  });

  it("lists alarms as text with IST time", async () => {
    alarms([alarm, { ...alarm, since: "garbage" }]);
    renderApp();
    const banner = await screen.findByRole("alert");
    expect(banner).toHaveTextContent("2 alarms need attention");
    expect(banner).toHaveTextContent("<b>Square-off</b> is blocked");
    expect(banner).toHaveTextContent("Since 19 Nov, 10:00 IST (square_off_blocked)");
    expect(banner).toHaveTextContent("time unavailable");
    expect(banner.querySelector("b")).toBeNull();
    expect(screen.getByRole("contentinfo")).toHaveTextContent(DISCLAIMER);
  });

  it.each([
    ["a non-list", { alarms: [] }],
    ["a bad item", [alarm, { code: "x", message: 1, since: "y" }]],
  ])("says alarms are unknown for %s", async (_n, body) => {
    alarms(body);
    renderApp();
    expect(await screen.findByRole("alert")).toHaveTextContent("Alarms unknown");
  });

  it("keeps the last list, labelled out of date, when a later read fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    alarms([alarm]);
    renderApp();
    await screen.findByText("1 alarm needs attention");
    server.use(http.get("/api/v1/alarms", () => HttpResponse.error()));
    await vi.advanceTimersByTimeAsync(5_100);
    await screen.findByText("Alarms unknown.");
    expect(screen.getByRole("alert")).toHaveTextContent("may be out of date");
    expect(screen.getByRole("alert")).toHaveTextContent("is blocked");
  });

  it("stays unknown, not checking, while retrying a list that has never been read, then recovers", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    server.use(http.get(URL, () => HttpResponse.error()));
    renderApp();
    await screen.findByText("Alarms unknown.");
    let retries = 0;
    server.use(
      http.get(URL, () => {
        retries += 1;
        return delay("infinite");
      }),
    );
    await vi.advanceTimersByTimeAsync(5_100);
    await waitFor(() => expect(retries).toBe(1));
    expect(screen.getByText("Alarms unknown.")).toBeVisible();
    expect(screen.queryByText("Checking alarms...")).toBeNull();
  });

  it.each([
    ["no answer", () => HttpResponse.error()],
    ["a server fault", () => HttpResponse.json({}, { status: 500 })],
    [
      "a body that is not JSON",
      () => new HttpResponse("<html>", { headers: { "Content-Type": "application/json" } }),
    ],
    ["an empty body", () => new HttpResponse(null, { headers: { "Content-Length": "0" } })],
    ["a null item", () => HttpResponse.json([null])],
  ])("says unknown after %s, and reads again until it works", async (_n, reply) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    server.use(http.get(URL, reply));
    renderApp();
    await screen.findByText("Alarms unknown.");
    alarms([alarm]);
    await vi.advanceTimersByTimeAsync(5_100);
    await screen.findByText("1 alarm needs attention");
    expect(screen.queryByText("Alarms unknown.")).toBeNull();
  });

  it("does not keep showing 'no alarms' when a later read fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    renderApp();
    await screen.findByRole("region", { name: "Kill switch" });
    await waitFor(() => expect(screen.queryByText(/alarm/i)).toBeNull());
    server.use(http.get(URL, () => HttpResponse.error()));
    await vi.advanceTimersByTimeAsync(5_100);
    await screen.findByText("Alarms unknown.");
    expect(screen.getByRole("alert")).not.toHaveTextContent("out of date");
  });

  describe("age limit, when no new read result arrives", () => {
    /** The first read answers; every later one hangs, and its 10 s abort never fires. */
    async function readOnceThenHang(list: object[]) {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      vi.spyOn(AbortSignal, "timeout").mockImplementation(() => new AbortController().signal);
      let reads = 0;
      server.use(
        http.get(URL, () => (++reads === 1 ? HttpResponse.json(list) : delay("infinite"))),
      );
      const { client } = renderApp({ route: "/nope" });
      await waitFor(() => expect(client.getQueryData(keys.alarms)).toEqual(list));
      return () => reads;
    }

    it("stops showing an empty list as all clear", async () => {
      const reads = await readOnceThenHang([]);
      await act(() => vi.advanceTimersByTimeAsync(13_000));
      expect(reads()).toBe(2);
      expect(screen.queryByText(/alarm/i)).toBeNull();
      await act(() => vi.advanceTimersByTimeAsync(3_000));
      expect(screen.getByRole("alert")).toHaveTextContent("Alarms unknown.");
      expect(screen.getByRole("alert")).not.toHaveTextContent("out of date");
    });

    it("labels a non-empty list out of date", async () => {
      await readOnceThenHang([alarm]);
      await screen.findByText("1 alarm needs attention");
      await act(() => vi.advanceTimersByTimeAsync(16_000));
      expect(screen.getByRole("alert")).toHaveTextContent("Alarms unknown.");
      expect(screen.getByRole("alert")).toHaveTextContent("may be out of date");
      expect(screen.getByRole("alert")).toHaveTextContent("is blocked");
    });

    it.each([
      ["jumps ahead (sleep or a throttled tab)", 600_000],
      ["is set back", -600_000],
    ])("says unknown within a second when the clock %s", async (_n, jump) => {
      await readOnceThenHang([]);
      vi.setSystemTime(Date.now() + jump);
      await act(() => vi.advanceTimersByTimeAsync(1_100));
      expect(screen.getByRole("alert")).toHaveTextContent("Alarms unknown.");
    });
  });

  it("never ages out while reads keep working, and clears after a late good read", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    renderApp({ route: "/nope" });
    await screen.findByRole("region", { name: "Kill switch" });
    for (let n = 0; n < 40; n += 1) {
      await act(() => vi.advanceTimersByTimeAsync(1_000));
      expect(screen.queryByText("Alarms unknown.")).toBeNull();
    }
    vi.setSystemTime(Date.now() + 600_000);
    await act(() => vi.advanceTimersByTimeAsync(1_100));
    await screen.findByText("Alarms unknown.");
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    await waitFor(() => expect(screen.queryByText("Alarms unknown.")).toBeNull());
  });

  it("gives up a hung read after 10 s and says unknown", async () => {
    const started: AbortController[] = [];
    const spy = vi.spyOn(AbortSignal, "timeout").mockImplementation(() => {
      const c = new AbortController();
      started.push(c);
      return c.signal;
    });
    let hung = 0;
    server.use(
      http.get(URL, () => {
        hung += 1;
        return delay("infinite");
      }),
    );
    renderApp({ route: "/nope" }); // no page fetch
    await waitFor(() => expect(hung).toBe(1));
    await screen.findByText("Checking alarms...");
    expect(new Set(spy.mock.calls.map(([ms]) => ms))).toEqual(new Set([10_000]));
    await act(async () =>
      started.forEach((c) => c.abort(new DOMException("limit", "TimeoutError"))),
    );
    await screen.findByText("Alarms unknown.");
  });

  it("keeps reading in a hidden tab, and a 401 stops the reads without clearing to 'no alarms'", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    alarms([alarm]);
    renderApp();
    await screen.findByText("1 alarm needs attention");
    let reads = 0;
    server.use(
      http.get(URL, () => {
        reads += 1;
        return HttpResponse.json({}, { status: 401 });
      }),
    );
    await vi.advanceTimersByTimeAsync(5_100);
    await screen.findByText("Alarms unknown.");
    await vi.advanceTimersByTimeAsync(20_000);
    expect(reads).toBe(1);
    expect(screen.getByText("Alarms unknown.")).toBeVisible();
  });

  it.each([
    [
      "many long alarms",
      () =>
        HttpResponse.json(
          Array.from({ length: 50 }, () => ({ ...alarm, message: "x".repeat(500) })),
        ),
    ],
    ["an unreadable list", () => HttpResponse.error()],
    ["a hung list", () => delay("infinite")],
  ])("leaves Engage above the banner and usable with %s", async (_n, reply) => {
    let posts = 0;
    server.use(
      http.get(URL, reply),
      http.post("/api/v1/killswitch/engage", () => {
        posts += 1;
        return HttpResponse.error();
      }),
    );
    renderApp();
    const panel = await screen.findByRole("region", { name: "Kill switch" });
    const banner = await screen.findByText(/alarms need attention|Alarms unknown|Checking alarms/);
    const button = within(panel).getByRole("button", { name: "Engage kill switch" });
    expect(button.compareDocumentPosition(banner) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await userEvent.click(button);
    await userEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "Engage now" }),
    );
    await waitFor(() => expect(posts).toBe(1));
  });
});
