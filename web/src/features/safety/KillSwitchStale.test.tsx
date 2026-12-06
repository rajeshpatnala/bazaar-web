import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, renderHook, screen, waitFor, within } from "@testing-library/react";
import { delay, http, HttpResponse } from "msw";
import { killSwitchOn } from "../../mocks/safety";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import { useTooOld } from "./useTooOld";

const KS = "/api/v1/killswitch";
const panel = () => screen.findByRole("region", { name: "Kill switch" });
const engageBtn = (p: HTMLElement) => within(p).getByRole("button", { name: "Engage kill switch" });
const shows = (p: HTMLElement, tag: string) =>
  waitFor(() => expect(within(p).getByText(tag)).toBeVisible());
/** The pinned bar alone: what stays on screen when the rest has scrolled away. */
const bar = (p: HTMLElement) => within(p.querySelector<HTMLElement>(".safety-bar")!);
const settle = () => act(() => new Promise((r) => setTimeout(r, 50)));

/** From here no request times out by itself. Returns the limits, so a test can fire them. */
function hangTimeLimits() {
  const limits: AbortController[] = [];
  vi.spyOn(AbortSignal, "timeout").mockImplementation(() => {
    limits.push(new AbortController());
    return limits[limits.length - 1]!.signal;
  });
  return limits;
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("an old reading", () => {
  const T0 = new Date("2026-11-19T04:30:05Z");

  /** One good read at T0, then every later read hangs; its time limit fires only if a test aborts it. */
  async function readThenHung(tag = "OFF") {
    vi.useFakeTimers({ shouldAdvanceTime: true, now: T0 });
    const limits = hangTimeLimits();
    renderApp({ route: "/nope" });
    const p = await panel();
    await shows(p, tag);
    server.use(http.get(KS, () => delay("infinite")));
    return { p, limits };
  }
  const unknown = (p: HTMLElement) => {
    expect(within(p).getByText("UNKNOWN")).toBeVisible();
    expect(within(p).queryByText("OFF")).toBeNull();
    expect(within(p).queryByText(/^read /)).toBeNull();
    expect(engageBtn(p)).toBeEnabled();
    expect(bar(p).getByText("UNKNOWN")).toBeVisible();
    expect(bar(p).queryByText(/^(OFF|ENGAGED)$|^read /)).toBeNull();
  };

  it("shows OFF only with its IST read time, and UNKNOWN once a hung read leaves it past the bound", async () => {
    const { p, limits } = await readThenHung();
    expect(bar(p).getByText("OFF")).toBeVisible();
    const time = bar(p).getByText(/^read 10:00:0\d IST$/);
    expect(time.closest("[aria-live]")).toBeNull(); // not announced on every poll
    await act(() => vi.advanceTimersByTimeAsync(13_000));
    expect(within(p).getByText("OFF")).toBeVisible();
    await act(() => vi.advanceTimersByTimeAsync(3_000));
    unknown(p);
    const old = time.textContent!;
    server.resetHandlers();
    act(() => limits.forEach((l) => l.abort(new DOMException("limit", "TimeoutError"))));
    await settle();
    await act(() => vi.advanceTimersByTimeAsync(5_500)); // the next poll reads again
    await shows(p, "OFF");
    expect(within(p).getByText(/^read .* IST$/).textContent! > old).toBe(true);
  });

  it("takes the release away when an ENGAGED read grows old, also in a dialog already open", async () => {
    server.use(http.get(KS, () => HttpResponse.json(killSwitchOn)));
    const { p } = await readThenHung("ENGAGED");
    fireEvent.click(within(p).getByRole("button", { name: "Release..." }));
    fireEvent.change(screen.getByLabelText("Release phrase"), { target: { value: "a phrase" } });
    const confirm = screen.getByRole("button", { name: "Confirm release" });
    expect(confirm).toBeEnabled();
    await act(() => vi.advanceTimersByTimeAsync(16_000));
    unknown(p);
    expect(within(p).queryByRole("button", { name: "Release..." })).toBeNull();
    expect(confirm).toBeDisabled();
  });

  it("shows ENGAGED with its read time too", async () => {
    server.use(http.get(KS, () => HttpResponse.json(killSwitchOn)));
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    expect(within(p).getByText(/^read \d\d:\d\d:\d\d IST$/)).toBeVisible();
  });

  it.each([
    ["the computer slept", 60_000],
    ["the clock was set back before the read", -60_000],
    // The read is 8 s old, so 5 s back leaves a plausible age of 3 s.
    ["the clock was set back by less than the read's age", -5_000],
  ])("is UNKNOWN within a second when %s", async (_n, step) => {
    const { p } = await readThenHung();
    await act(() => vi.advanceTimersByTimeAsync(8_000));
    expect(within(p).getByText("OFF")).toBeVisible();
    vi.setSystemTime(Date.now() + step);
    await act(() => vi.advanceTimersByTimeAsync(1_100));
    unknown(p);
  });

  it("is checked as soon as the tab is shown again, without waiting for a timer", async () => {
    const { p } = await readThenHung();
    vi.useFakeTimers({ now: Date.now() + 60_000 }); // frozen: no timer runs from here
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    unknown(p);
  });

  it.each([
    ["was already old", -15_000],
    ["was stamped in the future (clock set back)", 5_000],
  ])("is old from the first frame when the read %s as the screen appeared", (_n, offset) => {
    const readAt = Date.now() + offset;
    const seen: boolean[] = [];
    renderHook(() => {
      seen.push(useTooOld(readAt, 15_000));
    });
    expect(seen[0]).toBe(true);
  });
});

describe("the unreachable alert", () => {
  const ALERT = /Cannot reach the Bazaar server/;
  const AUTH = "/api/v1/auth/me";
  const fault = () => HttpResponse.error();
  const refused = () =>
    HttpResponse.json({ status: 401, code: "unauthenticated" }, { status: 401 });

  it("clears by itself when a repeat of a first probe that failed gets through", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    server.use(http.get(AUTH, fault));
    renderApp();
    await screen.findByText(ALERT);
    let held = 0;
    let fail = () => {};
    server.use(
      http.get(AUTH, () => {
        held += 1;
        return new Promise<Response>((answer) => {
          fail = () => answer(HttpResponse.error());
        });
      }),
    );
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    await waitFor(() => expect(held).toBe(1));
    expect(screen.getByText(ALERT)).toBeVisible(); // not "Checking session..." again
    server.resetHandlers();
    fail();
    await settle(); // the failure lands first, so the next repeat is already scheduled
    await act(() => vi.advanceTimersByTimeAsync(5_500)); // the next one works
    expect(await panel()).toBeVisible();
    expect(screen.queryByText(ALERT)).toBeNull();
  });

  it("gives up a hung probe after 10 s", async () => {
    const started = hangTimeLimits();
    let calls = 0;
    server.use(
      http.get(AUTH, () => {
        calls += 1;
        return delay("infinite");
      }),
    );
    renderApp();
    await waitFor(() => expect(calls).toBe(1));
    expect(vi.mocked(AbortSignal.timeout).mock.calls).toEqual([[10_000]]);
    act(() => started[0]!.abort(new DOMException("limit", "TimeoutError")));
    expect(await screen.findByText(ALERT)).toBeVisible();
  });

  it("clears on a newer kill switch read, stays clear while it works and returns when it fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    renderApp();
    await shows(await panel(), "OFF");
    let probes = 0;
    server.use(
      http.get(AUTH, () => {
        probes += 1;
        return HttpResponse.error();
      }),
    );
    await act(() => vi.advanceTimersByTimeAsync(60_100));
    fireEvent(window, new Event("visibilitychange"));
    await screen.findByText(ALERT); // the older read does not hide a newer failure
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    await waitFor(() => expect(screen.queryByText(ALERT)).toBeNull());
    const before = probes;
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    expect(probes).toBeGreaterThan(before); // another failed probe does not bring it back
    expect(screen.queryByText(ALERT)).toBeNull();
    server.use(http.get(KS, fault));
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    expect(await screen.findByText(ALERT)).toBeVisible();
  });

  it.each([
    ["the kill switch read then hangs", 0, 16_000],
    ["the clock is then set back", -30_000, 1_100],
  ])("comes back, with the probe still failing, when %s", async (_n, step, wait) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    renderApp({ route: "/nope" });
    await shows(await panel(), "OFF");
    server.use(http.get(AUTH, fault));
    await act(() => vi.advanceTimersByTimeAsync(60_100));
    fireEvent(window, new Event("visibilitychange"));
    await screen.findByText(ALERT);
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    await waitFor(() => expect(screen.queryByText(ALERT)).toBeNull()); // the newer read hides it
    hangTimeLimits();
    server.use(http.get(KS, () => delay("infinite")));
    vi.setSystemTime(Date.now() + step);
    await act(() => vi.advanceTimersByTimeAsync(wait));
    expect(screen.getByText(ALERT)).toBeVisible();
  });

  it("never lifts a session-ended latch, by itself or on a kill switch read, and does not repeat a 401", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let probes = 0;
    server.use(
      http.get(AUTH, () => {
        probes += 1;
        return refused();
      }),
    );
    const { client } = renderApp();
    await screen.findByText("Session ended");
    await act(() => vi.advanceTimersByTimeAsync(20_000));
    expect(probes).toBe(1);
    server.use(http.get(AUTH, fault));
    await act(() => client.refetchQueries({ queryKey: ["auth", "me"] }));
    act(() => void client.setQueryData(["killswitch"], killSwitchOn));
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    expect(screen.getByText("Session ended")).toBeVisible();
    expect(screen.queryByRole("button")).toBeNull();
  });
});
