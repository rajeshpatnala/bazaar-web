import { afterEach, describe, expect, it, vi } from "vitest";
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { setCsrfToken } from "../../api/client";
import { problemFixture } from "../../mocks/handlers";
import { killSwitchOff, killSwitchOn } from "../../mocks/safety";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";

const KS = "/api/v1/killswitch";
const panel = () => screen.findByRole("region", { name: "Kill switch" });
const read = (body: object) => server.use(http.get(KS, () => HttpResponse.json(body)));
const shows = (p: HTMLElement, tag: string) =>
  waitFor(() => expect(within(p).getByText(tag)).toBeVisible());

async function openRelease(p: HTMLElement) {
  await userEvent.click(await within(p).findByRole("button", { name: "Release..." }));
  const d = await screen.findByRole("dialog");
  return {
    d,
    input: within(d).getByLabelText("Release phrase"),
    confirm: within(d).getByRole("button", { name: "Confirm release" }),
  };
}
async function submitRelease(p: HTMLElement, phrase: string) {
  const { input, confirm } = await openRelease(p);
  await userEvent.type(input, phrase);
  await userEvent.click(confirm);
}
const engageButton = (p: HTMLElement) =>
  within(p).getByRole("button", { name: "Engage kill switch" });
async function engageWith(p: HTMLElement, reason: string) {
  await userEvent.click(engageButton(p));
  const d = await screen.findByRole("dialog");
  await userEvent.type(within(d).getByLabelText("Reason (optional)"), reason);
  await userEvent.click(within(d).getByRole("button", { name: "Engage now" }));
}

/** Replaces the native timer behind `AbortSignal.timeout`; `expire` ends every limit started so far. */
function controlTimeouts() {
  const started: { ms: number; limit: AbortController }[] = [];
  vi.spyOn(AbortSignal, "timeout").mockImplementation((ms) => {
    const limit = new AbortController();
    started.push({ ms, limit });
    return limit.signal;
  });
  const expire = () =>
    act(async () => {
      for (const s of started) {
        expect(s.ms).toBe(10_000);
        s.limit.abort(new DOMException("limit", "TimeoutError"));
      }
    });
  return { expire };
}

/** An engage clicked during a held release. The first engage answers at once; `second` answers the resend. */
async function engageDuringHeldRelease(second: () => Promise<Response>) {
  let state = killSwitchOn;
  const engages: unknown[] = [];
  let finishRelease!: () => void;
  const releaseGate = new Promise<void>((r) => (finishRelease = r));
  server.use(
    http.get(KS, () => HttpResponse.json(state)),
    http.post(`${KS}/release`, async () => {
      await releaseGate;
      state = killSwitchOff;
      return HttpResponse.json(killSwitchOff);
    }),
    http.post(`${KS}/engage`, async ({ request }) => {
      engages.push(await request.json());
      return engages.length === 1 ? HttpResponse.json(killSwitchOn) : second();
    }),
  );
  renderApp();
  const p = await panel();
  await shows(p, "ENGAGED");
  await submitRelease(p, "some phrase");
  await engageWith(p, "stop again");
  await waitFor(() => expect(engages).toHaveLength(1));
  return { p, engages, finishRelease };
}

function expectUnconfirmed(p: HTMLElement) {
  expect(within(p).getByText("UNKNOWN")).toBeVisible();
  expect(within(p).queryByText("OFF")).toBeNull();
  expect(engageButton(p)).toBeDisabled();
  expect(within(p).queryByRole("button", { name: "Release..." })).toBeNull();
}

/** Counts release POSTs and answers each with "released". */
function countReleases() {
  const count = { posts: 0 };
  server.use(
    http.post(`${KS}/release`, () => {
      count.posts += 1;
      return HttpResponse.json(killSwitchOff);
    }),
  );
  return count;
}

afterEach(() => {
  vi.restoreAllMocks();
  setCsrfToken(null);
  vi.useRealTimers();
});

describe("release", () => {
  it("needs a typed phrase: no POST from opening, a blank phrase or Enter", async () => {
    read(killSwitchOn);
    const count = countReleases();
    renderApp();
    const { input, confirm } = await openRelease(await panel());
    expect(input).toHaveValue("");
    expect(confirm).toBeDisabled();
    await userEvent.type(input, "   ");
    expect(confirm).toBeDisabled();
    await userEvent.type(input, "words{Enter}");
    // The server caps the text at 500 bytes.
    await userEvent.clear(input);
    await userEvent.paste("\u00e9".repeat(251));
    expect(confirm).toBeDisabled();
    expect(count.posts).toBe(0);
  });

  it("sends the phrase exactly as typed and shows no OFF until the re-read says so", async () => {
    let sent: unknown;
    let state = killSwitchOn;
    let finish!: () => void;
    const gate = new Promise<void>((r) => (finish = r));
    server.use(
      http.get(KS, () => HttpResponse.json(state)),
      http.post(`${KS}/release`, async ({ request }) => {
        sent = await request.json();
        await gate;
        state = killSwitchOff;
        return HttpResponse.json(killSwitchOff);
      }),
    );
    const { client } = renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await submitRelease(p, " My Phrase ");
    await within(p).findByText(/Sending your request/);
    expect(within(p).queryByText("OFF")).toBeNull();
    expect(within(p).getByRole("button", { name: "Engage kill switch" })).toBeEnabled();
    finish();
    await shows(p, "OFF");
    expect(sent).toEqual({ phrase: " My Phrase ", engage_count: killSwitchOn.engage_count });
    const kept = client
      .getMutationCache()
      .getAll()
      .map((m) => m.state.variables);
    expect(JSON.stringify(kept)).not.toContain("My Phrase");
  });

  it("does not trust a 200 'released' reply when the re-read still says engaged", async () => {
    let reads = 0;
    server.use(
      http.get(KS, () => {
        reads += 1;
        return HttpResponse.json(killSwitchOn);
      }),
    );
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await submitRelease(p, "some phrase");
    await waitFor(() => expect(reads).toBeGreaterThanOrEqual(2));
    await shows(p, "ENGAGED");
    expect(within(p).queryByText("OFF")).toBeNull();
  });

  it("is unknown, never released, when the reply is lost and the re-read fails", async () => {
    read(killSwitchOn);
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    server.use(
      http.get(KS, () => HttpResponse.error()),
      http.post(`${KS}/release`, () => HttpResponse.error()),
    );
    await submitRelease(p, "some phrase");
    expect(await within(p).findByRole("alert")).toHaveTextContent("Release: no clear answer");
    await within(p).findByText(/Cannot confirm the state/);
    expect(within(p).queryByText("OFF")).toBeNull();
    expect(within(p).queryByRole("button", { name: "Release..." })).toBeNull();
  });

  it("shows a wrong-phrase refusal, stays engaged, and does not keep the phrase", async () => {
    read(killSwitchOn);
    const body = {
      ...problemFixture(403, "release_phrase_mismatch"),
      detail: "The phrase does not match.",
    };
    server.use(http.post(`${KS}/release`, () => HttpResponse.json(body, { status: 403 })));
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await submitRelease(p, "nope");
    expect(await within(p).findByRole("alert")).toHaveTextContent(
      "Release failed. The phrase does not match.",
    );
    await shows(p, "ENGAGED");
    expect((await openRelease(p)).input).toHaveValue("");
  });

  it.each([
    ["the state stops being confirmed", () => HttpResponse.error()],
    [
      "the engage reason changes",
      () => HttpResponse.json({ ...killSwitchOn, reason: "daily loss" }),
    ],
  ])("disables confirm when %s under the open dialog", async (_n, later) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    read(killSwitchOn);
    const count = countReleases();
    renderApp();
    const { d, input, confirm } = await openRelease(await panel());
    expect(d).toHaveTextContent("It was engaged for: manual stop");
    await userEvent.type(input, "some phrase");
    expect(confirm).toBeEnabled();
    server.use(http.get(KS, later));
    await vi.advanceTimersByTimeAsync(5_100);
    await waitFor(() => expect(confirm).toBeDisabled());
    // Latched: the same reading as before comes back, and the open dialog stays disabled.
    read(killSwitchOn);
    await vi.advanceTimersByTimeAsync(5_100);
    // Only the recovered panel says "Reason: manual stop"; the open dialog, inside the same region, words it differently.
    const region = screen.getByRole("region", { name: "Kill switch", hidden: true });
    await waitFor(() => expect(region).toHaveTextContent("Reason: manual stop"));
    expect(confirm).toBeDisabled();
    expect(d).toHaveTextContent("state changed or is no longer confirmed");
    expect(count.posts).toBe(0);
  });

  it.each([
    ["succeeds", () => HttpResponse.json(killSwitchOff)],
    ["gets no answer", () => HttpResponse.error()],
  ])(
    "stays engaged when a release that %s lands after an engage clicked during it",
    async (_n, answer) => {
      let state = killSwitchOn;
      const engages: unknown[] = [];
      let finish!: () => void;
      const gate = new Promise<void>((r) => (finish = r));
      server.use(
        http.get(KS, () => HttpResponse.json(state)),
        http.post(`${KS}/release`, async () => {
          await gate;
          state = killSwitchOff;
          return answer();
        }),
        http.post(`${KS}/engage`, async ({ request }) => {
          engages.push(await request.json());
          state = killSwitchOn;
          return HttpResponse.json(killSwitchOn);
        }),
      );
      renderApp();
      const p = await panel();
      await shows(p, "ENGAGED");
      await submitRelease(p, "some phrase");
      await engageWith(p, "stop again");
      // The first engage goes at once; the release is still held.
      await waitFor(() => expect(engages).toHaveLength(1));
      await within(p).findByText(/Sending your request/);
      finish();
      await shows(p, "ENGAGED");
      expect(engages).toEqual([{ reason: "stop again" }, { reason: "stop again" }]);
      // That release has ended, so the next engage is sent once.
      await userEvent.click(within(p).getByRole("button", { name: "Engage kill switch" }));
      await userEvent.click(
        within(await screen.findByRole("dialog")).getByRole("button", { name: "Engage now" }),
      );
      await shows(p, "ENGAGED");
      expect(engages).toHaveLength(3);
    },
  );

  it.each(["is answered with a 500", "hits the 10 s limit"])(
    "stays unknown while the second engage is held, then says the result is unknown when it %s",
    async (end) => {
      const limits = end === "hits the 10 s limit" ? controlTimeouts() : null;
      let answer!: (r: Response) => void;
      const held = new Promise<Response>((r) => (answer = r));
      const { p, engages, finishRelease } = await engageDuringHeldRelease(() => held);
      finishRelease();
      await waitFor(() =>
        expect(engages).toEqual([{ reason: "stop again" }, { reason: "stop again" }]),
      );
      // The release has answered "released" by now. Nothing may show as confirmed until the second engage ends.
      await act(() => new Promise((r) => setTimeout(r, 50)));
      expectUnconfirmed(p);
      expect(within(p).queryByRole("alert")).toBeNull();
      // The re-read fails too, so the end state is unconfirmed as well.
      server.use(http.get(KS, () => HttpResponse.error()));
      if (limits) await limits.expire();
      else answer(HttpResponse.json(problemFixture(500, "internal"), { status: 500 }));
      expect(await within(p).findByText(/^Engage: .*so the result is unknown/)).toBeVisible();
      await within(p).findByText(/Cannot confirm the state/);
      expect(within(p).queryByText("OFF")).toBeNull();
      expect(within(p).queryByRole("button", { name: "Release..." })).toBeNull();
      expect(engageButton(p)).toBeEnabled(); // once nothing is in flight, engaging is offered again
      expect(engages).toHaveLength(2); // never retried by itself
    },
  );

  it("sends the engage again, with the same reason, when the 10 s limit ends the release", async () => {
    const limits = controlTimeouts();
    let answer!: (r: Response) => void;
    const held = new Promise<Response>((r) => (answer = r));
    const { p, engages } = await engageDuringHeldRelease(() => held);
    expect(engages).toHaveLength(1);
    await limits.expire(); // the release never answers
    await waitFor(() =>
      expect(engages).toEqual([{ reason: "stop again" }, { reason: "stop again" }]),
    );
    expectUnconfirmed(p);
    answer(HttpResponse.json(killSwitchOn));
    await shows(p, "ENGAGED");
    expect(await within(p).findByRole("alert")).toHaveTextContent("Release: no clear answer");
    expect(engageButton(p)).toBeEnabled();
  });

  it.each([
    ["a latch only", { ...killSwitchOff, latched: true }],
    ["a missing reason", { engaged: true, readable: true, latched: true, engage_count: "boot.0" }],
    ["an empty reason", { ...killSwitchOn, reason: "" }],
  ])("says the last engage may not have been saved, with %s", async (_n, body) => {
    read(body);
    renderApp();
    const { d, input, confirm } = await openRelease(await panel());
    expect(d).toHaveTextContent(
      "No saved reason: the last engage may not have been saved. Find out why before you release.",
    );
    expect(d).not.toHaveTextContent("It was engaged for");
    await userEvent.type(input, "some phrase");
    expect(confirm).toBeEnabled();
  });

  it("does not say that when a reason is saved", async () => {
    read(killSwitchOn);
    renderApp();
    const { d } = await openRelease(await panel());
    expect(d).toHaveTextContent("It was engaged for: manual stop");
    expect(d).not.toHaveTextContent("No saved reason");
  });
});
