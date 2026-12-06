import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { delay, http, HttpResponse } from "msw";
import { createMemoryRouter } from "react-router";
import { RouterProvider } from "react-router/dom";
import { Providers, makeQueryClient } from "../../app/providers";
import { routes } from "../../app/routes";
import { setCsrfToken } from "../../api/client";
import { problemFixture } from "../../mocks/handlers";
import { killSwitchOff, killSwitchOn } from "../../mocks/safety";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";

const KS = "/api/v1/killswitch";
const panel = () => screen.findByRole("region", { name: "Kill switch" });
const engageBtn = (p: HTMLElement) => within(p).getByRole("button", { name: "Engage kill switch" });
const read = (body: object) => server.use(http.get(KS, () => HttpResponse.json(body)));
const problem = (status: number, code: string, detail: string) =>
  HttpResponse.json({ ...problemFixture(status, code), detail }, { status });
const shows = (p: HTMLElement, tag: string) =>
  waitFor(() => expect(within(p).getByText(tag)).toBeVisible());

const clickInDialog = async (name: string) =>
  userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name }));
async function openEngage(p: HTMLElement, reason: string) {
  await userEvent.click(engageBtn(p));
  const d = await screen.findByRole("dialog");
  if (reason) {
    await userEvent.click(within(d).getByLabelText("Reason (optional)"));
    await userEvent.paste(reason);
  }
  return d;
}
async function engage(p: HTMLElement) {
  await userEvent.click(engageBtn(p));
  await clickInDialog("Engage now");
}

/** Replaces the native timer behind `AbortSignal.timeout`, so a test can let the limit expire. */
function controlTimeouts() {
  const started: AbortController[] = [];
  const spy = vi.spyOn(AbortSignal, "timeout").mockImplementation(() => {
    const c = new AbortController();
    started.push(c);
    return c.signal;
  });
  const expire = () =>
    act(async () => started.forEach((c) => c.abort(new DOMException("limit", "TimeoutError"))));
  return { spy, expire };
}

afterEach(() => {
  vi.restoreAllMocks();
  setCsrfToken(null);
  vi.useRealTimers();
});

describe("kill switch state", () => {
  it.each(["/", "/ideas", "/nope"])("offers Engage on %s", async (route) => {
    renderApp({ route });
    const p = await panel();
    await shows(p, "OFF");
    expect(engageBtn(p)).toBeEnabled();
  });

  it("keeps Engage when the page below it crashes", async () => {
    const Crash = (): never => {
      throw new Error("boom");
    };
    const [shell] = routes;
    const children = [
      {
        errorElement: shell!.children![0]!.errorElement,
        children: [{ index: true, element: <Crash /> }],
      },
    ];
    const router = createMemoryRouter([{ path: "/", element: shell!.element, children }]);
    render(
      <Providers client={makeQueryClient()}>
        <RouterProvider router={router} />
      </Providers>,
    );
    await screen.findByText(/Something went wrong showing this page/);
    expect(engageBtn(await panel())).toBeEnabled();
  });

  it.each([
    ["engaged", killSwitchOn, "ENGAGED"],
    ["latched only", { ...killSwitchOff, latched: true }, "ENGAGED"],
    ["unreadable", { ...killSwitchOff, readable: false }, "UNKNOWN"],
    ["a wrong-typed flag", { ...killSwitchOff, engaged: "no" }, "UNKNOWN"],
    ["a missing flag", { engaged: false, readable: true }, "UNKNOWN"],
    ["a non-string reason", { ...killSwitchOff, reason: 4 }, "UNKNOWN"],
  ])("never shows OFF when %s, and keeps Engage", async (_n, body, tag) => {
    read(body);
    renderApp();
    const p = await panel();
    await waitFor(() => expect(within(p).queryByText(/Checking/)).toBeNull());
    expect(within(p).getByText(tag)).toBeVisible();
    expect(within(p).queryByText("OFF")).toBeNull();
    expect(engageBtn(p)).toBeEnabled();
    if (tag !== "ENGAGED")
      expect(within(p).queryByRole("button", { name: "Release..." })).toBeNull();
  });

  it("is unknown while loading, with Engage already there", async () => {
    server.use(http.get(KS, () => delay("infinite")));
    renderApp();
    const p = await panel();
    expect(within(p).getByText("UNKNOWN")).toBeVisible();
    expect(engageBtn(p)).toBeEnabled();
  });

  it("drops a cached OFF when a later poll fails, and recovers on a later poll", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    server.use(http.get(KS, () => HttpResponse.error()));
    await vi.advanceTimersByTimeAsync(5_100);
    await shows(p, "UNKNOWN");
    expect(within(p).queryByText("OFF")).toBeNull();
    read(killSwitchOff);
    await vi.advanceTimersByTimeAsync(5_100);
    await shows(p, "OFF");
  });

  it("gives up a hung read after 10 s and drops the cached OFF", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { spy, expire } = controlTimeouts();
    renderApp({ route: "/nope" }); // no page fetch, so every timeout seen is the kill switch's
    const p = await panel();
    await shows(p, "OFF");
    let hung = 0;
    server.use(
      http.get(KS, () => {
        hung += 1;
        return delay("infinite");
      }),
    );
    await vi.advanceTimersByTimeAsync(5_100);
    await waitFor(() => expect(hung).toBe(1));
    expect(new Set(spy.mock.calls.map(([ms]) => ms))).toEqual(new Set([10_000])); // at least one call, none other
    await expire();
    await shows(p, "UNKNOWN");
    expect(within(p).queryByText("OFF")).toBeNull();
  });

  it("stays unknown, not checking, while retrying a read that has never worked", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    server.use(http.get(KS, () => HttpResponse.error()));
    renderApp();
    const p = await panel();
    await within(p).findByText(/Cannot confirm the state/);
    let retries = 0;
    server.use(
      http.get(KS, () => {
        retries += 1;
        return delay("infinite");
      }),
    );
    await vi.advanceTimersByTimeAsync(5_100);
    await waitFor(() => expect(retries).toBe(1));
    expect(within(p).getByText(/Cannot confirm the state/)).toBeVisible();
    expect(within(p).queryByText(/Checking/)).toBeNull();
  });

  it("keeps polling in a hidden tab and stops after a 401", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    try {
      renderApp();
      const p = await panel();
      await shows(p, "OFF");
      let reads = 0;
      server.use(
        http.get(KS, () => {
          reads += 1;
          return problem(401, "unauthenticated", "No session.");
        }),
      );
      await vi.advanceTimersByTimeAsync(5_100);
      await within(p).findByText(/session has ended/);
      await vi.advanceTimersByTimeAsync(20_000);
      expect(reads).toBe(1);
    } finally {
      hidden.mockRestore();
    }
  });

  it("renders a hostile reason as text only, and hides it when off", async () => {
    const reason = '<img src=x onerror="alert(1)"><b>released</b>';
    read({ ...killSwitchOn, reason });
    const { unmount } = renderApp();
    const p = await panel();
    expect(await within(p).findByText(reason)).toBeVisible();
    expect(p.querySelector("img, b")).toBeNull();
    unmount();
    read({ ...killSwitchOff, reason });
    renderApp();
    const off = await panel();
    await shows(off, "OFF");
    expect(within(off).queryByText(reason)).toBeNull();
  });
});

describe("engage", () => {
  it("posts once, only after the confirm step, with CSRF, and shows only what the re-read says", async () => {
    let state = killSwitchOff;
    let posts = 0;
    let sent: unknown;
    let csrf: string | null = null;
    let finish!: () => void;
    const gate = new Promise<void>((r) => (finish = r));
    server.use(
      http.get(KS, () => HttpResponse.json(state)),
      http.post(`${KS}/engage`, async ({ request }) => {
        posts += 1;
        sent = await request.json();
        csrf = request.headers.get("X-CSRF-Token");
        await gate;
        state = killSwitchOn;
        return HttpResponse.json(state);
      }),
    );
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    await userEvent.click(engageBtn(p));
    await clickInDialog("Cancel");
    expect(screen.queryByRole("dialog")).toBeNull();
    await engage(p);
    await within(p).findByText(/Sending your request/);
    expect(within(p).queryByText("OFF")).toBeNull();
    finish();
    await shows(p, "ENGAGED");
    expect(sent).toEqual({ reason: "" });
    expect(posts).toBe(1);
    expect(csrf).toBe("test-csrf");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("gives up a hung engage after 10 s, says the result is unknown and offers Engage again", async () => {
    const { spy, expire } = controlTimeouts();
    let posts = 0;
    server.use(
      http.post(`${KS}/engage`, () => {
        posts += 1;
        return delay("infinite");
      }),
    );
    renderApp({ route: "/nope" }); // no page fetch, so every timeout seen is the kill switch's
    const p = await panel();
    await shows(p, "OFF");
    await engage(p);
    await waitFor(() => expect(posts).toBe(1));
    expect(engageBtn(p)).toBeDisabled();
    expect(new Set(spy.mock.calls.map(([ms]) => ms))).toEqual(new Set([10_000])); // at least one call, none other
    await expire();
    expect(await within(p).findByRole("alert")).toHaveTextContent("result is unknown");
    await waitFor(() => expect(engageBtn(p)).toBeEnabled());
  });

  it("says to engage again when the result is unclear and the re-read still says OFF", async () => {
    server.use(
      http.post(`${KS}/engage`, () =>
        problem(408, "request_timeout", "The request took too long."),
      ),
    );
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    await engage(p);
    expect(await within(p).findByRole("alert")).toHaveTextContent(
      "Engage again unless the state above shows ENGAGED.",
    );
    await shows(p, "OFF");
    expect(engageBtn(p)).toBeEnabled();
  });

  it("says before and after engaging that accepted orders are not cancelled", async () => {
    const kept = "Orders already accepted are not cancelled and open positions are not closed.";
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    expect(p).toHaveTextContent(kept); // the Why panel
    await userEvent.click(engageBtn(p));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent(kept);
    expect(dialog).toHaveTextContent("new entries are blocked");
    expect(dialog).toHaveTextContent("Once saved, it stays on after a restart.");
  });

  it("shows on the engaged state that accepted orders are not cancelled", async () => {
    read(killSwitchOn);
    renderApp();
    const p = await panel();
    await shows(p, "ENGAGED");
    expect(p.querySelector(".safety-status")).toHaveTextContent(
      "New entries are blocked. Orders already accepted are not cancelled and open positions are not closed.",
    );
  });

  it("never promises that an unsaved engage survives a restart", async () => {
    server.use(
      http.post(`${KS}/engage`, () =>
        problem(503, "kill_switch_not_saved", "Latched but not saved."),
      ),
    );
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    await engage(p);
    await within(p).findByRole("alert");
    // Every mention of a restart on the screen carries the "once saved" condition.
    const claims = p.textContent!.match(/[^.]*stays on after a restart/g)!;
    expect(claims).not.toHaveLength(0);
    for (const claim of claims) expect(claim).toContain("Once saved");
  });

  it("shows the server's not-saved refusal and re-reads the latched state", async () => {
    let state = killSwitchOff;
    server.use(
      http.get(KS, () => HttpResponse.json(state)),
      http.post(`${KS}/engage`, () => {
        state = killSwitchOn;
        return problem(503, "kill_switch_not_saved", "Latched but not saved. Retry engaging.");
      }),
    );
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    await engage(p);
    expect(await within(p).findByRole("alert")).toHaveTextContent(
      "Engage failed. Latched but not saved.",
    );
    await shows(p, "ENGAGED");
  });

  it.each([
    ["no answer", () => HttpResponse.error()],
    ["a server timeout", () => problem(408, "request_timeout", "The request took too long.")],
    ["a server fault", () => problem(500, "internal", "Something went wrong.")],
  ])("says the result is unknown after %s, never the old OFF", async (_n, reply) => {
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    server.use(
      http.get(KS, () => HttpResponse.error()),
      http.post(`${KS}/engage`, reply),
    );
    await engage(p);
    expect(await within(p).findByRole("alert")).toHaveTextContent("result is unknown");
    await within(p).findByText(/Cannot confirm the state/);
    expect(within(p).queryByText("OFF")).toBeNull();
    expect(engageBtn(p)).toBeEnabled();
  });
});

describe("engage reason", () => {
  /** Opens the dialog, enters the reason, clicks "Engage now" once and returns what was POSTed. */
  async function sentFor(reason: string) {
    const sent: unknown[] = [];
    server.use(
      http.post(`${KS}/engage`, async ({ request }) => {
        sent.push(await request.json());
        return HttpResponse.json(killSwitchOn);
      }),
    );
    renderApp();
    const d = await openEngage(await panel(), reason);
    const warned = within(d).queryByRole("alert")?.textContent ?? null;
    const now = within(d).getByRole("button", { name: "Engage now" });
    expect(now).toBeEnabled();
    await userEvent.click(now);
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(screen.queryByRole("dialog")).toBeNull();
    return { body: sent[0], warned };
  }

  // "é" is 2 bytes, "₹" (the rupee sign) 3 and "\u{1f6d1}" 4, so characters and bytes differ.
  it.each([
    ["empty text", ""],
    ["plain text", "bad prices"],
    ["500 one-byte characters", "a".repeat(500)],
    ["250 two-byte characters", "é".repeat(250)],
    ["rupee signs making 500 bytes", "₹".repeat(166) + "ab"],
    ["125 four-byte characters", "\u{1f6d1}".repeat(125)],
  ])("sends %s as typed, with no warning", async (_n, reason) => {
    expect(await sentFor(reason)).toEqual({ body: { reason }, warned: null });
  });

  it.each([
    ["501 one-byte characters", "a".repeat(501)],
    ["251 two-byte characters", "é".repeat(251)],
    ["501 bytes in 251 characters", "é".repeat(250) + "a"],
    ["rupee signs making 501 bytes", "₹".repeat(167)],
    ["four-byte characters making 501 bytes", "\u{1f6d1}".repeat(125) + "a"],
  ])("warns beforehand about %s and engages with a blank reason", async (_n, reason) => {
    const { body, warned } = await sentFor(reason);
    expect(body).toEqual({ reason: "" });
    expect(warned).toContain(
      "over 500 bytes, so it will not be saved: Engage now engages with a blank reason.",
    );
  });

  it("keeps the too-long text uncut, and drops the warning once it is short enough", async () => {
    renderApp();
    const d = await openEngage(await panel(), "a".repeat(501));
    const input = within(d).getByLabelText("Reason (optional)");
    expect(input).toHaveValue("a".repeat(501));
    await userEvent.type(input, "{Backspace}");
    expect(within(d).queryByRole("alert")).toBeNull();
  });

  it("replaces a lone half of a character pair, which the server could not read", async () => {
    expect((await sentFor("stop \ud800")).body).toEqual({ reason: "stop �" });
  });

  it("adds no step: first focus and one Tab to Engage now are as before, with the box after the buttons", async () => {
    renderApp();
    const d = await openEngage(await panel(), "");
    expect(within(d).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await userEvent.tab();
    const now = within(d).getByRole("button", { name: "Engage now" });
    expect(now).toHaveFocus();
    const input = within(d).getByLabelText("Reason (optional)");
    expect(now.compareDocumentPosition(input) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(input).not.toBeRequired();
  });

  it("starts empty again after Cancel", async () => {
    renderApp();
    const p = await panel();
    await openEngage(p, "old text");
    await clickInDialog("Cancel");
    const d = await openEngage(p, "");
    expect(within(d).getByLabelText("Reason (optional)")).toHaveValue("");
  });

  /** Records each engage body; `reply` answers them all. */
  function countEngages(reply: () => Response = () => HttpResponse.json(killSwitchOn)) {
    const sent: unknown[] = [];
    server.use(
      http.post(`${KS}/engage`, async ({ request }) => {
        sent.push(await request.json());
        return reply();
      }),
    );
    return sent;
  }
  const settle = () => act(() => new Promise((r) => setTimeout(r, 50)));

  it.each([
    ["the typed reason", "bad prices", "bad prices"],
    ["a blank reason when it is 501 bytes", "a".repeat(501), ""],
  ])("engages once on Enter in the box, with %s", async (_n, typed, reason) => {
    const sent = countEngages();
    renderApp();
    const d = await openEngage(await panel(), typed);
    await userEvent.type(within(d).getByLabelText("Reason (optional)"), "{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
    await settle();
    expect(sent).toEqual([{ reason }]);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each([
    ["an input method is composing", { isComposing: true }],
    ["Safari ends a composition", { keyCode: 229 }],
    ["the key is repeating", { repeat: true }],
    ["another key is pressed", { key: "a" }],
  ])("sends nothing from the box when %s", async (_n, init) => {
    const sent = countEngages();
    renderApp();
    const d = await openEngage(await panel(), "bad prices");
    fireEvent.keyDown(within(d).getByLabelText("Reason (optional)"), { key: "Enter", ...init });
    await settle();
    expect(sent).toEqual([]);
    expect(screen.getByRole("dialog")).toBeVisible();
  });

  it("turns spell check off and says the reason is recorded, so no secrets", async () => {
    renderApp();
    const d = await openEngage(await panel(), "");
    const input = within(d).getByLabelText("Reason (optional)");
    expect(input).toHaveAttribute("spellcheck", "false");
    expect(input).toHaveAccessibleDescription(
      /Enter in this box does the same.*recorded in logs and history, so do not type passwords, keys or tokens\./,
    );
  });

  it("keeps the warning attached to the box and to Engage now while the reason is too long", async () => {
    renderApp();
    const d = await openEngage(await panel(), "a".repeat(501));
    const input = within(d).getByLabelText("Reason (optional)");
    const now = within(d).getByRole("button", { name: "Engage now" });
    expect(input).toHaveAccessibleDescription(/will not be saved.*recorded in logs/);
    expect(now).toHaveAccessibleDescription(/will not be saved/);
    await userEvent.type(input, "{Backspace}");
    expect(input).not.toHaveAccessibleDescription(/will not be saved/);
    expect(now).not.toHaveAttribute("aria-describedby");
  });

  it("is anchored at the top, so the warning cannot move the buttons", async () => {
    renderApp();
    const d = await openEngage(await panel(), "");
    expect(d.parentElement).toHaveClass("ui-backdrop", "ui-backdrop-top");
  });

  it("offers the reason of a failed engage again, until Cancel", async () => {
    const sent = countEngages(() => problem(500, "internal", "Something went wrong."));
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    await userEvent.click(
      within(await openEngage(p, "bad prices")).getByRole("button", { name: "Engage now" }),
    );
    await within(p).findByText(/result is unknown/);
    await waitFor(() => expect(engageBtn(p)).toBeEnabled());
    let d = await openEngage(p, "");
    expect(within(d).getByLabelText("Reason (optional)")).toHaveValue("bad prices");
    await userEvent.click(within(d).getByRole("button", { name: "Engage now" })); // nothing waits on the box
    await waitFor(() => expect(sent).toEqual([{ reason: "bad prices" }, { reason: "bad prices" }]));
    await within(p).findByText(/result is unknown/);
    await waitFor(() => expect(engageBtn(p)).toBeEnabled());
    await openEngage(p, "");
    await clickInDialog("Cancel");
    d = await openEngage(p, "");
    expect(within(d).getByLabelText("Reason (optional)")).toHaveValue("");
  });

  it("does not offer the reason again after an engage that worked", async () => {
    const sent = countEngages();
    renderApp();
    const p = await panel();
    await userEvent.click(
      within(await openEngage(p, "bad prices")).getByRole("button", { name: "Engage now" }),
    );
    await waitFor(() => expect(sent).toHaveLength(1));
    await waitFor(() => expect(engageBtn(p)).toBeEnabled());
    const d = await openEngage(p, "");
    expect(within(d).getByLabelText("Reason (optional)")).toHaveValue("");
  });
});
