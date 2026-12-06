import { readdirSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { delay, http, HttpResponse } from "msw";
import { setCsrfToken } from "../../api/client";
import { killSwitchOff, killSwitchOn } from "../../mocks/safety";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";

const KS = "/api/v1/killswitch";
const SRC = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const readCss = (file: string) =>
  readFileSync(resolve(SRC, file), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
/** The declarations of the first rule for a selector, in any order and layout. */
function rule(file: string, selector: string): string[] {
  const body = new RegExp(`(?:^|\\n)${selector.replace(/\./g, "\\.")}\\s*\\{([^}]*)\\}`).exec(
    readCss(file),
  )![1]!;
  return body
    .split(";")
    .map((d) => d.replace(/\s+/g, " ").trim())
    .filter(Boolean);
}
const barOf = (p: HTMLElement) => p.querySelector<HTMLElement>(".safety-bar")!;
const panel = () => screen.findByRole("region", { name: "Kill switch" });
const engageBtn = (p: HTMLElement) => within(p).getByRole("button", { name: "Engage kill switch" });
const shows = (p: HTMLElement, tag: string) =>
  waitFor(() => expect(within(p).getByText(tag)).toBeVisible());
const settle = () => act(() => new Promise((r) => setTimeout(r, 50)));
const hotkey = (target: Element = document.body, init: object = {}) =>
  fireEvent.keyDown(target, { key: "K", code: "KeyK", ctrlKey: true, shiftKey: true, ...init });
const engageDialog = () => screen.queryByRole("dialog", { name: "Engage the kill switch" });

/** Counts every write; none of them answers unless a test says so. */
function countWrites() {
  const sent = { engage: 0, release: 0 };
  server.use(
    http.post(`${KS}/engage`, () => {
      sent.engage += 1;
      return delay("infinite");
    }),
    http.post(`${KS}/release`, () => {
      sent.release += 1;
      return delay("infinite");
    }),
  );
  return sent;
}

afterEach(() => {
  vi.restoreAllMocks();
  setCsrfToken(null);
});

describe("kill switch hotkey (Ctrl+Shift+K)", () => {
  it("only opens the confirm, with Cancel focused, so a following Enter sends nothing", async () => {
    const sent = countWrites();
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    expect(engageBtn(p)).toHaveAttribute("aria-keyshortcuts", "Control+Shift+K");
    expect(screen.getAllByRole("region", { name: "Kill switch" })).toHaveLength(1);
    hotkey();
    hotkey(); // pressing it again opens no second dialog and confirms nothing
    await settle();
    expect(screen.getAllByRole("dialog")).toHaveLength(1); // one owner of the hotkey, also with the pinned bar mounted
    expect(within(engageDialog()!).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await userEvent.keyboard("{Enter}");
    await settle();
    expect(engageDialog()).toBeNull();
    expect(sent).toEqual({ engage: 0, release: 0 });
  });

  it("opens above the order review while an approve is in flight, and takes the keys", async () => {
    const sent = countWrites();
    let approvals = 0;
    server.use(
      http.post("/api/v1/approvals/:id/approve", () => {
        approvals += 1;
        return delay("infinite");
      }),
    );
    renderApp({ route: "/ideas" });
    await userEvent.click(
      (await screen.findAllByRole("button", { name: "Review paper order" }))[0]!,
    );
    const review = await screen.findByRole("dialog", { name: "Review paper order" });
    const approve = await within(review).findByRole("button", { name: "Approve paper order" });
    await userEvent.click(approve);
    await waitFor(() => expect(approvals).toBe(1));
    hotkey(approve);
    const top = engageDialog()!;
    // Last in the body, after the review's backdrop: that is what draws it on top.
    expect(document.body.lastElementChild).toBe(top.parentElement);
    expect(within(top).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await userEvent.tab({ shift: true });
    expect(top).toContainElement(document.activeElement as HTMLElement);
    await userEvent.keyboard("{Escape}");
    expect(engageDialog()).toBeNull();
    expect(review).toBeInTheDocument();
    expect(review).toContainElement(document.activeElement as HTMLElement);
    expect(sent.engage).toBe(0);
    hotkey(review);
    await userEvent.click(within(engageDialog()!).getByRole("button", { name: "Engage now" }));
    await waitFor(() => expect(sent).toEqual({ engage: 1, release: 0 }));
    expect(review).toBeInTheDocument();
    expect(approvals).toBe(1);
  });

  it("works while typing the release phrase, releases nothing and keeps the phrase on Cancel", async () => {
    const sent = countWrites();
    server.use(http.get(KS, () => HttpResponse.json(killSwitchOn)));
    renderApp();
    const p = await panel();
    await userEvent.click(await within(p).findByRole("button", { name: "Release..." }));
    const box = screen.getByLabelText("Release phrase");
    await userEvent.type(box, "a phrase");
    await userEvent.keyboard("{Control>}{Shift>}K{/Shift}{/Control}");
    expect(engageDialog()).not.toBeNull();
    expect(box).toHaveValue("a phrase");
    await userEvent.click(within(engageDialog()!).getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("dialog", { name: "Release the kill switch" })).toHaveFocus();
    expect(box).toHaveValue("a phrase");
    expect(sent).toEqual({ engage: 0, release: 0 });
  });

  it("can engage from above the release dialog, which then cannot release", async () => {
    const sent = countWrites();
    server.use(http.get(KS, () => HttpResponse.json(killSwitchOn)));
    renderApp();
    await userEvent.click(await within(await panel()).findByRole("button", { name: "Release..." }));
    await userEvent.type(screen.getByLabelText("Release phrase"), "a phrase");
    hotkey(screen.getByLabelText("Release phrase"));
    await userEvent.click(within(engageDialog()!).getByRole("button", { name: "Engage now" }));
    await waitFor(() => expect(sent.engage).toBe(1));
    const confirm = screen.getByRole("button", { name: "Confirm release" });
    await waitFor(() => expect(confirm).toBeDisabled());
    expect(sent).toEqual({ engage: 1, release: 0 });
  });

  it("still opens the confirm when the state cannot be read", async () => {
    server.use(http.get(KS, () => new HttpResponse(null, { status: 500 })));
    renderApp();
    await shows(await panel(), "UNKNOWN");
    hotkey();
    expect(engageDialog()).not.toBeNull();
  });

  const closings: [string, () => unknown][] = [
    [
      "Cancel",
      () => userEvent.click(within(engageDialog()!).getByRole("button", { name: "Cancel" })),
    ],
    ["Escape", () => userEvent.keyboard("{Escape}")],
    [
      "Engage now",
      () => userEvent.click(within(engageDialog()!).getByRole("button", { name: "Engage now" })),
    ],
    [
      "Enter in the reason box",
      () => userEvent.type(within(engageDialog()!).getByLabelText("Reason (optional)"), "{Enter}"),
    ],
  ];
  /** Tabs until the button has focus, as a keyboard user would. */
  async function tabTo(button: HTMLElement) {
    for (let i = 0; i < 20 && document.activeElement !== button; i += 1) await userEvent.tab();
    expect(button).toHaveFocus();
  }
  /** Two presses, then a held key. */
  async function pressEnterAgain() {
    await userEvent.keyboard("{Enter}{Enter}");
    await userEvent.keyboard("{Enter>5/}");
    await settle();
  }

  it.each(closings)(
    "after %s over the order review, Enter cannot approve",
    async (_n, closeConfirm) => {
      countWrites();
      let approvals = 0;
      server.use(
        http.post("/api/v1/approvals/:id/approve", () => {
          approvals += 1;
          return delay("infinite");
        }),
      );
      renderApp({ route: "/ideas" });
      await userEvent.click(
        (await screen.findAllByRole("button", { name: "Review paper order" }))[0]!,
      );
      const review = await screen.findByRole("dialog", { name: "Review paper order" });
      const approve = await within(review).findByRole("button", { name: "Approve paper order" });
      await waitFor(() => expect(approve).toBeEnabled());
      await tabTo(approve);
      hotkey(approve);
      await closeConfirm();
      expect(engageDialog()).toBeNull();
      expect(review).toHaveFocus();
      await pressEnterAgain();
      expect(approve).toBeEnabled(); // still pressable, so only the focus kept it safe
      expect(approve).not.toHaveFocus();
      expect(approvals).toBe(0);
      await userEvent.tab({ shift: true }); // from the box itself, still trapped
      expect(review).toContainElement(document.activeElement as HTMLElement);
      expect(review).not.toHaveFocus();
    },
  );

  it.each(closings)(
    "after %s over the release dialog, Enter cannot release",
    async (_n, closeConfirm) => {
      const sent = countWrites();
      server.use(http.get(KS, () => HttpResponse.json(killSwitchOn)));
      renderApp();
      await userEvent.click(
        await within(await panel()).findByRole("button", { name: "Release..." }),
      );
      const under = screen.getByRole("dialog");
      await userEvent.type(screen.getByLabelText("Release phrase"), "a phrase");
      const confirm = screen.getByRole("button", { name: "Confirm release" });
      await tabTo(confirm);
      hotkey(confirm);
      await closeConfirm();
      expect(under).toHaveFocus();
      await pressEnterAgain();
      expect(confirm).not.toHaveFocus();
      expect(sent.release).toBe(0);
    },
  );

  it.each(closings)(
    "after %s with no dialog under it, focus goes to the bar",
    async (name, closeConfirm) => {
      countWrites();
      renderApp();
      const p = await panel();
      await shows(p, "OFF");
      const elsewhere = screen.getByRole("link", { name: "Ideas" });
      elsewhere.focus();
      hotkey(elsewhere);
      await closeConfirm();
      expect(engageDialog()).toBeNull();
      // While the engage is being sent the button is disabled and cannot take focus, so the bar has it.
      expect(name === "Cancel" || name === "Escape" ? engageBtn(p) : barOf(p)).toHaveFocus();
    },
  );

  it.each(closings)(
    "follows the same focus rule when the bar's button opened it: %s",
    async (name, closeConfirm) => {
      countWrites();
      renderApp();
      const p = await panel();
      await shows(p, "OFF");
      fireEvent.click(engageBtn(p)); // no focus on click, as in Safari: the opener is the body
      await closeConfirm();
      expect(name === "Cancel" || name === "Escape" ? engageBtn(p) : barOf(p)).toHaveFocus();
    },
  );

  it.each(closings.slice(0, 2))(
    "%s puts focus on the pinned button without moving the page",
    async (_n, closeConfirm) => {
      renderApp();
      const p = await panel();
      hotkey();
      const focus = vi.spyOn(engageBtn(p), "focus");
      await closeConfirm();
      expect(focus.mock.calls).toEqual([[{ preventScroll: true }]]);
    },
  );

  it("opens from another page with no dialog open", async () => {
    renderApp({ route: "/ideas" });
    await screen.findAllByRole("button", { name: "Review paper order" });
    await panel();
    hotkey();
    expect(engageDialog()).not.toBeNull();
  });

  it("does nothing once the session has ended: nothing opens, is swallowed or is sent", async () => {
    const sent = countWrites();
    server.use(http.get("/api/v1/auth/me", () => new HttpResponse(null, { status: 401 })));
    renderApp();
    await screen.findByRole("heading", { name: "Session ended" });
    expect(hotkey()).toBe(true);
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(sent).toEqual({ engage: 0, release: 0 });
  });

  it("keeps dialog titles at the page heading size, now that dialogs are outside the page", () => {
    expect(rule("shared/ui/ui.css", ".ui-modal h2")).toEqual(
      expect.arrayContaining(["font-size: 1.9rem", "font-weight: 400"]),
    );
  });

  it("leaves focus in the top dialog when the dialog under it closes", async () => {
    server.use(http.get(KS, () => HttpResponse.json(killSwitchOn)));
    renderApp();
    await userEvent.click(await within(await panel()).findByRole("button", { name: "Release..." }));
    const under = screen.getByRole("dialog");
    hotkey(screen.getByLabelText("Release phrase"));
    const focused = within(engageDialog()!).getByRole("button", { name: "Cancel" });
    expect(focused).toHaveFocus();
    fireEvent.click(within(under).getByRole("button", { name: "Cancel" }));
    expect(under).not.toBeInTheDocument();
    expect(focused).toHaveFocus(); // not moved at all
  });

  it.each([
    ["without Ctrl", { ctrlKey: false }],
    ["without Shift", { shiftKey: false }],
    ["with Alt (AltGr)", { altKey: true }],
    ["with Cmd", { metaKey: true }],
    ["with another letter", { key: "L", code: "KeyL" }],
    ["with another letter on the K position (Dvorak)", { key: "T", code: "KeyK" }],
    ["on key repeat", { repeat: true }],
  ])("does nothing %s", async (_n, init) => {
    renderApp();
    await panel();
    hotkey(document.body, init);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("works on a non-Latin layout, and swallows the browser's own use of the chord", async () => {
    renderApp();
    await panel();
    expect(hotkey(document.body, { key: "क", code: "KeyK" })).toBe(false);
    expect(engageDialog()).not.toBeNull();
  });

  it("waits, like the button, while an engage is being sent", async () => {
    const sent = countWrites();
    renderApp();
    const p = await panel();
    hotkey();
    await userEvent.click(within(engageDialog()!).getByRole("button", { name: "Engage now" }));
    await waitFor(() => expect(engageBtn(p)).toBeDisabled());
    hotkey();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(sent.engage).toBe(1);
  });
});

describe("pinned stop bar", () => {
  it("holds the status and the stop button and nothing else", async () => {
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    expect(barOf(p)).toHaveTextContent(
      /^Kill switch OFFread \d\d:\d\d:\d\d ISTEngage kill switch$/,
    );
    expect(within(barOf(p)).getAllByRole("button")).toEqual([engageBtn(p)]);
    // A direct child of main once the section's own box is gone, and no scrolling box in between.
    expect(p.parentElement).toHaveClass("shell-main");
  });

  // jsdom lays nothing out, so the rules that make it stick are pinned here; the real-browser look is in T2.
  it("is the one sticky rule, with nothing that stops it sticking", () => {
    const files = readdirSync(SRC, { recursive: true, encoding: "utf8" }).filter((f) =>
      f.endsWith(".css"),
    );
    const all = files.map(readCss).join("\n");
    expect(all.match(/position:\s*sticky/g)).toHaveLength(1);
    expect(rule("shared/ui/ui.css", ".safety-bar")).toEqual(
      expect.arrayContaining(["position: sticky", "top: 0", "z-index: 5"]),
    );
    expect(rule("shared/ui/ui.css", ".safety-panel")).toContain("display: contents");
    // No rule, also inside @media, may make an element around the bar clip or scroll.
    const around = /^(html|body|main|:root|\*)(?![\w-])|\.shell(-main)?(?![\w-])/;
    const scrollers = [...all.matchAll(/([^{};]+)\{([^{}]*)\}/g)]
      .filter(([, list]) =>
        list!.split(",").some((one) =>
          around.test(
            one
              .trim()
              .split(/[\s>+~]+/)
              .pop()!,
          ),
        ),
      )
      .flatMap(([, , body]) => body!.match(/(?<![\w-])overflow(-[xy])?\s*:[^;]*/g) ?? [])
      .filter((declaration) => !/:\s*(visible|clip)(\s+(visible|clip))?\s*$/.test(declaration));
    expect(scrollers).toEqual([]);
    expect(rule("styles.css", "html")).toEqual(
      expect.arrayContaining(["scroll-padding-top: 7.5rem", "scroll-padding-bottom: 6rem"]),
    );
  });
});

// CR-212-1: the failure text scrolls with the page, while the bar the owner pressed stays on screen.
describe("a failure seen from the pinned bar", () => {
  const refused = (status: number) => HttpResponse.json({ status, code: "refused" }, { status });
  /** The box around the failure, once it has appeared in the kill switch panel. */
  const failureIn = async (p: HTMLElement) => (await within(p).findByRole("alert")).parentElement!;
  const engageNow = () =>
    userEvent.click(within(engageDialog()!).getByRole("button", { name: "Engage now" }));

  it("has focus, and scrolls into view, before the bar can show OFF again", async () => {
    let failed = false;
    let answer = () => {};
    const held = new Promise<void>((done) => (answer = done));
    server.use(
      http.get(KS, async () => {
        if (failed) await held;
        return HttpResponse.json(killSwitchOff);
      }),
      http.post(`${KS}/engage`, () => {
        failed = true;
        return refused(500);
      }),
    );
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    fireEvent.click(engageBtn(p));
    await engageNow();
    const failure = await failureIn(p);
    expect(failure).toHaveFocus();
    expect(focus.mock.calls[focus.mock.contexts.lastIndexOf(failure)]).toEqual([]); // no preventScroll
    expect(within(barOf(p)).queryByText("OFF")).toBeNull();
    answer();
    await waitFor(() => expect(within(barOf(p)).getByText("OFF")).toBeVisible());
    expect(failure).toHaveFocus();
  });

  it("has focus when a release fails", async () => {
    server.use(
      http.get(KS, () => HttpResponse.json(killSwitchOn)),
      http.post(`${KS}/release`, () => refused(500)),
    );
    renderApp();
    const p = await panel();
    await userEvent.click(await within(p).findByRole("button", { name: "Release..." }));
    await userEvent.type(screen.getByLabelText("Release phrase"), "a phrase");
    await userEvent.click(screen.getByRole("button", { name: "Confirm release" }));
    expect(await failureIn(p)).toHaveFocus();
  });

  it("has focus when the session-ended text appears", async () => {
    server.use(http.get(KS, () => refused(401)));
    renderApp();
    const text = await within(await panel()).findByText(/^Your session has ended/);
    expect(text.parentElement).toHaveFocus();
  });

  it("leaves focus in an open dialog, and still announces itself", async () => {
    let fail = () => {};
    const held = new Promise<void>((done) => (fail = done));
    server.use(http.post(`${KS}/engage`, () => held.then(() => refused(500))));
    renderApp({ route: "/ideas" });
    const open = (await screen.findAllByRole("button", { name: "Review paper order" }))[0]!;
    const p = await panel();
    hotkey();
    await engageNow();
    await userEvent.click(open);
    const review = await screen.findByRole("dialog", { name: "Review paper order" });
    fail();
    const failure = await failureIn(p); // role="alert"
    await settle();
    expect(failure).not.toHaveFocus();
    expect(review).toContainElement(document.activeElement as HTMLElement);
  });
});
