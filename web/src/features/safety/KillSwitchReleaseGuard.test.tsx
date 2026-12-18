// LIVE slice 43b, acceptance tests: the release carries the `engage_count` the dialog showed (AC-432), and the panel
// copy about restarts (AC-413).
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
const PHRASE = "some phrase";
/** Only the refused state renders this text, so waiting for it waits for the refusal itself. */
const REFUSED = "The switch was engaged again after you looked at it.";
const engagedAt = (engage_count: string) => ({ ...killSwitchOn, engage_count });

const panel = () => screen.findByRole("region", { name: "Kill switch" });
const shows = (p: HTMLElement, tag: string) =>
  waitFor(() => expect(within(p).getByText(tag)).toBeVisible());
const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

/** Opens the release dialog and types the phrase, without confirming. */
async function typeRelease(p: HTMLElement) {
  await userEvent.click(await within(p).findByRole("button", { name: "Release..." }));
  const d = await screen.findByRole("dialog");
  await userEvent.type(within(d).getByLabelText("Release phrase"), PHRASE);
  return { d, confirm: within(d).getByRole("button", { name: "Confirm release" }) };
}

/** A server whose count the test moves. Every release body is kept; `answer` decides the reply. */
type Sw = { count: string; engaged: boolean; reads: number; sent: unknown[] };
function fakeSwitch(answer: (sw: Sw) => Response | Promise<Response>) {
  const sw: Sw = { count: "boot.1", engaged: true, reads: 0, sent: [] };
  server.use(
    http.get(KS, () => {
      sw.reads += 1;
      return HttpResponse.json(
        sw.engaged ? engagedAt(sw.count) : { ...killSwitchOff, engage_count: sw.count },
      );
    }),
    http.post(`${KS}/release`, async ({ request }) => {
      sw.sent.push(await request.json());
      return answer(sw);
    }),
  );
  return sw;
}

const changed = () =>
  HttpResponse.json(
    { ...problemFixture(409, "kill_switch_changed"), detail: REFUSED },
    { status: 409, headers: { "Content-Type": "application/problem+json" } },
  );
const released = (sw: { count: string; engaged: boolean }) => {
  sw.engaged = false;
  return HttpResponse.json({ ...killSwitchOff, engage_count: sw.count });
};

afterEach(() => {
  vi.useRealTimers();
  setCsrfToken(null);
});

describe("AC-432: release is tied to the engage count", () => {
  it("ac432 sends the engage_count that the dialog showed, with the phrase", async () => {
    const sw = fakeSwitch(released);
    sw.count = "boot.7";
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    const { confirm } = await typeRelease(p);
    await userEvent.click(confirm);
    await shows(p, "OFF");
    expect(sw.sent).toEqual([{ phrase: PHRASE, engage_count: "boot.7" }]);
  });

  it("ac432 refused_release_shows_engaged, then a new dialog sends the new count", async () => {
    // The switch is engaged again between the dialog's read and the POST.
    const sw = fakeSwitch((s) => {
      if (s.sent.length > 1) return released(s);
      s.count = "boot.2";
      return changed();
    });
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await userEvent.click((await typeRelease(p)).confirm);

    expect(await screen.findByText(REFUSED, { exact: false })).toBeVisible();
    // If the refusal keeps the dialog open, it cannot confirm again.
    const open = screen.queryByRole("dialog");
    if (open) {
      expect(within(open).getByRole("button", { name: "Confirm release" })).toBeDisabled();
      await userEvent.click(within(open).getByRole("button", { name: "Cancel" }));
    }
    await shows(p, "ENGAGED");
    expect(within(p).queryByText("OFF")).toBeNull();

    await userEvent.click((await typeRelease(p)).confirm);
    await shows(p, "OFF");
    expect(sw.sent).toEqual([
      { phrase: PHRASE, engage_count: "boot.1" },
      { phrase: PHRASE, engage_count: "boot.2" },
    ]);
  });

  it("ac432 release_409_not_retried: one request per click, even for a double click", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answer!: () => void;
    const held = new Promise<void>((r) => (answer = r));
    const sw = fakeSwitch(async (s) => {
      await held;
      s.count = "boot.2";
      return changed();
    });
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await userEvent.dblClick((await typeRelease(p)).confirm);
    await waitFor(() => expect(sw.sent).toHaveLength(1));
    await act(async () => answer());
    expect(await screen.findByText(REFUSED, { exact: false })).toBeVisible();

    const reads = sw.reads;
    await advance(60_000);
    expect(sw.reads).toBeGreaterThan(reads); // time really passed: the state was polled again
    expect(sw.sent).toHaveLength(1);
  });

  it("ac432 confirm_disabled_when_count_changes, with the same reason on screen", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const sw = fakeSwitch(released);
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    const { d, confirm } = await typeRelease(p);
    expect(confirm).toBeEnabled();

    sw.count = "boot.2"; // a repeat engage: same reason, new count
    await advance(5_100);
    await waitFor(() => expect(confirm).toBeDisabled());
    expect(within(d).getByText(/state changed/i)).toBeVisible();
    await userEvent.click(confirm);
    await userEvent.type(within(d).getByLabelText("Release phrase"), "{Enter}");
    expect(sw.sent).toHaveLength(0);
    // Latched: a later read that shows the old value again does not re-enable this dialog.
    sw.count = "boot.1";
    const reads = sw.reads;
    await advance(5_100);
    expect(sw.reads).toBeGreaterThan(reads);
    expect(confirm).toBeDisabled();
    sw.count = "boot.2";
    await advance(5_100);

    await userEvent.click(within(d).getByRole("button", { name: "Cancel" }));
    const again = await typeRelease(p);
    expect(again.confirm).toBeEnabled();
    await userEvent.click(again.confirm);
    await waitFor(() => expect(sw.sent).toEqual([{ phrase: PHRASE, engage_count: "boot.2" }]));
  });

  it("ac432 keeps Confirm enabled while polls return the count the dialog showed", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const sw = fakeSwitch(released);
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    const { confirm } = await typeRelease(p);
    const reads = sw.reads;
    await advance(15_100);
    expect(sw.reads).toBeGreaterThan(reads);
    expect(confirm).toBeEnabled();
  });
});

describe("AC-432: a read or a release that goes wrong never shows OFF", () => {
  const noCount: Record<string, unknown> = { ...killSwitchOn };
  delete noCount.engage_count;
  const badReads: [string, object][] = [
    ["missing", noCount],
    ["null", { ...noCount, engage_count: null }],
    ["a number", { ...noCount, engage_count: 3 }],
    ["empty", { ...noCount, engage_count: "" }],
  ];

  it.each(badReads)(
    "ac432 a read with engage_count %s is not trusted: UNKNOWN, no Release",
    async (_n, body) => {
      server.use(http.get(KS, () => HttpResponse.json(body)));
      renderApp();
      const p = await panel();
      await shows(p, "UNKNOWN");
      expect(within(p).queryByText("OFF")).toBeNull();
      expect(within(p).queryByRole("button", { name: "Release..." })).toBeNull();
      expect(within(p).getByRole("button", { name: "Engage kill switch" })).toBeEnabled();
    },
  );

  it("ac432 a lost release answer ends ENGAGED with one request and an empty phrase box next time", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const sw = fakeSwitch(() => HttpResponse.error());
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await userEvent.click((await typeRelease(p)).confirm);
    expect(await screen.findByText(/Release: no clear answer/)).toBeVisible();
    await advance(15_100);
    await shows(p, "ENGAGED");
    expect(within(p).queryByText("OFF")).toBeNull();
    expect(sw.sent).toHaveLength(1);
    await userEvent.click(within(p).getByRole("button", { name: "Release..." }));
    expect(within(await screen.findByRole("dialog")).getByLabelText("Release phrase")).toHaveValue(
      "",
    );
    expect(sw.sent).toHaveLength(1);
  });

  it("ac432 a 409 followed by a failed re-read shows UNKNOWN, never OFF", async () => {
    fakeSwitch(() => {
      server.use(http.get(KS, () => HttpResponse.error()));
      return changed();
    });
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    await userEvent.click((await typeRelease(p)).confirm);
    expect(await screen.findByText(REFUSED, { exact: false })).toBeVisible();
    const open = screen.queryByRole("dialog");
    if (open) await userEvent.click(within(open).getByRole("button", { name: "Cancel" }));
    await shows(p, "UNKNOWN");
    expect(within(p).queryByText("OFF")).toBeNull();
  });
});

describe("AC-413: panel copy", () => {
  it("ac413 panel_copy_says_engaged_across_restarts", async () => {
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    // The wording agreed on the shared list. It keeps the "once saved" condition: an unsaved engage does not survive.
    expect(p).toHaveTextContent("Once saved, the real switch stays on after a restart");
    expect(p.textContent).not.toMatch(/\b(closes|will close) (your |all |open )*positions/i);
  });
});
