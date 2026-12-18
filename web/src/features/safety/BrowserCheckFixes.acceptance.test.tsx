// LIVE slice 51, acceptance tests for AC-127 (browser-check findings TS-s50-1..4).
// jsdom lays nothing out, so each layout rule is pinned by what causes it: which nodes may appear, which CSS reserves or
// wraps at 320 px, and what is done with the dialog's scroll position. Real positions are re-checked in a browser (T2).
import { readdirSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { delay, http, HttpResponse } from "msw";
import { setCsrfToken } from "../../api/client";
import { overviewFixture } from "../../mocks/account";
import { killSwitchOn } from "../../mocks/safety";
import { server } from "../../mocks/server";
import { DISCLAIMER } from "../../shared/disclaimer";
import { Modal } from "../../shared/ui/Modal";
import { renderApp } from "../../test/render";

vi.setConfig({ testTimeout: 20_000 });

const KS = "/api/v1/killswitch";
const TOO_LONG_REASON = /over 500 bytes, so it will not be saved/;
const TOO_LONG_PHRASE = /That is too long to be the phrase\./;
const STALE = /The kill switch state changed or is no longer confirmed\./;

const panel = () => screen.findByRole("region", { name: "Kill switch" });
const shows = (p: HTMLElement, tag: string) =>
  waitFor(() => expect(within(p).getByText(tag)).toBeVisible());
const engageBtn = (p: HTMLElement) => within(p).getByRole("button", { name: "Engage kill switch" });
const settle = () => act(() => new Promise((r) => setTimeout(r, 50)));
const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const hotkey = (target: Element = document.body) =>
  fireEvent.keyDown(target, { key: "K", code: "KeyK", ctrlKey: true, shiftKey: true });
const engageDialog = () => screen.queryByRole("dialog", { name: "Engage the kill switch" });
const follows = (a: Node, b: Node) =>
  Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
/** Puts text in a box in one step, without moving focus. */
const fill = (box: HTMLElement, value: string) => fireEvent.change(box, { target: { value } });

async function openEngage() {
  const p = await panel();
  await shows(p, "OFF");
  await userEvent.click(engageBtn(p));
  const d = engageDialog()!;
  return {
    p,
    d,
    cancel: within(d).getByRole("button", { name: "Cancel" }),
    now: within(d).getByRole("button", { name: "Engage now" }),
    box: within(d).getByLabelText("Reason (optional)"),
  };
}
async function openRelease() {
  const p = await panel();
  await userEvent.click(await within(p).findByRole("button", { name: "Release..." }));
  const d = screen.getByRole("dialog", { name: "Release the kill switch" });
  return {
    p,
    d,
    cancel: within(d).getByRole("button", { name: "Cancel" }),
    confirm: within(d).getByRole("button", { name: "Confirm release" }),
    box: within(d).getByLabelText("Release phrase"),
  };
}

/** An engaged switch whose engage count the test can move, which makes an open release dialog stale. */
function engagedSwitch() {
  const sw = { count: "boot.1" };
  server.use(http.get(KS, () => HttpResponse.json({ ...killSwitchOn, engage_count: sw.count })));
  return sw;
}

type Sent = { engage: { body: unknown; csrf: string | null }[]; release: unknown[] };
/** Records every write; none answers, so one request cannot be followed by a repeat the test did not ask for. */
function recordWrites(): Sent {
  const sent: Sent = { engage: [], release: [] };
  server.use(
    http.post(`${KS}/engage`, async ({ request }) => {
      sent.engage.push({ body: await request.json(), csrf: request.headers.get("X-CSRF-Token") });
      return delay("infinite");
    }),
    http.post(`${KS}/release`, async ({ request }) => {
      sent.release.push(await request.json());
      return delay("infinite");
    }),
  );
  return sent;
}

// ---- the stylesheets as a 320 px wide screen reads them ------------------------------------------------------------

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const WIDTH = 320;
type CssRule = { selector: string; decls: [string, string][] };

let parsed: CssRule[] | undefined;
function cssRules(): CssRule[] {
  if (parsed) return parsed;
  const files = readdirSync(SRC, { recursive: true, encoding: "utf8" })
    .filter((f) => f.endsWith(".css"))
    // styles.css imports the others first, so its own rules come last.
    .sort((a, b) => Number(a === "styles.css") - Number(b === "styles.css"));
  const out: CssRule[] = [];
  const applies = (query: string) => {
    if (!/^@(media|container)/.test(query) || /prefers-|print/.test(query)) return false;
    const max = [...query.matchAll(/(?:max-width\s*:|width\s*<=?)\s*([\d.]+)(px|rem|em)/g)];
    const min = [...query.matchAll(/(?:min-width\s*:|width\s*>=?)\s*([\d.]+)(px|rem|em)/g)];
    const px = (m: RegExpMatchArray) => Number(m[1]) * (m[2] === "px" ? 1 : 16);
    return (
      max.length + min.length > 0 &&
      max.every((m) => WIDTH <= px(m)) &&
      min.every((m) => WIDTH >= px(m))
    );
  };
  const walk = (css: string) => {
    let i = 0;
    while (i < css.length) {
      const open = css.indexOf("{", i);
      if (open < 0) return;
      const head = css.slice(i, open).split(";").pop()!.trim(); // drops @import lines
      let depth = 1;
      let end = open + 1;
      for (; end < css.length && depth > 0; end++)
        depth += css[end] === "{" ? 1 : css[end] === "}" ? -1 : 0;
      const body = css.slice(open + 1, end - 1);
      if (head.startsWith("@")) {
        if (applies(head)) walk(body);
      } else {
        const decls = body
          .split(";")
          .filter((d) => d.includes(":"))
          .map((d): [string, string] => [
            d.slice(0, d.indexOf(":")).trim(),
            d.slice(d.indexOf(":") + 1).trim(),
          ]);
        for (const selector of head.split(/,(?![^(]*\))/))
          out.push({ selector: selector.trim(), decls });
      }
      i = end;
    }
  };
  for (const f of files)
    walk(readFileSync(resolve(SRC, f), "utf8").replace(/\/\*[\s\S]*?\*\//g, ""));
  return (parsed = out);
}

/** The declared value of a property for an element: inline first, then specificity, then order. */
function styleOf(el: Element, property: string): string | undefined {
  const inline = (el as HTMLElement).style.getPropertyValue(property);
  if (inline) return inline;
  let best: { rank: number; value: string } | undefined;
  for (const { selector, decls } of cssRules()) {
    let hit: boolean;
    try {
      hit = el.matches(selector);
    } catch {
      continue; // pseudo-elements and selectors jsdom does not know
    }
    if (!hit) continue;
    const count = (re: RegExp) => selector.match(re)?.length ?? 0;
    const rank = count(/#[\w-]+/g) * 10_000 + count(/\.[\w-]+|\[|:(?!:|is|not|has|where)/g) * 100;
    for (const [name, value] of decls) {
      const important = /!important/.test(value) ? 1_000_000 : 0;
      if (name === property && (!best || rank + important >= best.rank)) {
        best = { rank: rank + important, value: value.replace(/\s*!important/, "") };
      }
    }
  }
  return best?.value;
}

/** A `min-height` in px, taking 16 px type with the app's 1.6 line height. Anything unreadable counts as 0. */
function minHeightPx(el: Element): number {
  const m = /^([\d.]+)(px|rem|em|lh)$/.exec(styleOf(el, "min-height") ?? "");
  if (!m) return 0;
  return Number(m[1]) * { px: 1, rem: 16, em: 16, lh: 25.6 }[m[2] as "px" | "rem" | "em" | "lh"];
}

// ---- reserved warning space -----------------------------------------------------------------------------------------

const elementsIn = (d: HTMLElement) => new Set<Element>(d.querySelectorAll("*"));

/**
 * The space a warning was drawn into: its nearest element that was already in the dialog when it opened. It must follow
 * the input, hold no control, reserve at least two lines of height and not cut its text off.
 */
function reservedSlot(
  d: HTMLElement,
  atOpen: Set<Element>,
  text: RegExp,
  input: HTMLElement,
): Element {
  const warning = within(d).getByText(text);
  expect(warning.closest('[role="alert"]'), "the warning is still announced").not.toBeNull();
  expect(follows(input, warning), "the warning renders after the input").toBe(true);
  let slot: Element | null = warning;
  while (slot && slot !== d && !atOpen.has(slot)) slot = slot.parentElement;
  expect(slot, "the warning's space exists from the moment the dialog opens").not.toBe(d);
  expect(slot!.querySelector("button, input"), "the space holds no control").toBeNull();
  expect(slot!.contains(input)).toBe(false);
  expect(slot!.getAttribute("role"), "the space is not itself an alert").not.toBe("alert");
  expect(follows(input, slot!), "the space is after the input").toBe(true);
  expect(
    minHeightPx(slot!),
    "the space has a min-height of at least two lines",
  ).toBeGreaterThanOrEqual(48);
  for (let n: Element | null = warning; n && n !== d; n = n.parentElement) {
    expect(styleOf(n, "max-height"), "the warning is not cut off").toBeUndefined();
    expect(styleOf(n, "overflow") ?? "visible").toBe("visible");
  }
  return slot!;
}
/** Every element that appeared since the dialog opened is inside reserved space, so nothing else can have moved. */
function onlyAddedInside(d: HTMLElement, atOpen: Set<Element>, slots: Element[]) {
  const stray = [...elementsIn(d)].filter(
    (e) => !atOpen.has(e) && !slots.some((s) => s.contains(e)),
  );
  expect(stray).toEqual([]);
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  setCsrfToken(null);
});

describe("AC-127 engage warning (TS-s50-1)", () => {
  it("ac127 engage_reason_warning_renders_after_the_input, in space that is there before it is needed", async () => {
    renderApp();
    const { d, cancel, now, box } = await openEngage();
    const atOpen = elementsIn(d);
    expect(within(d).queryByRole("alert")).toBeNull();

    fill(box, "a".repeat(500));
    expect(within(d).queryByRole("alert")).toBeNull();
    expect(
      within(d).queryByText(TOO_LONG_REASON),
      "no hidden copy of the warning under the cap",
    ).toBeNull();
    onlyAddedInside(d, atOpen, []);

    fill(box, "a".repeat(501));
    const slot = reservedSlot(d, atOpen, TOO_LONG_REASON, box);
    onlyAddedInside(d, atOpen, [slot]);
    // Cancel, Engage now, the box, then the warning's space.
    expect(follows(cancel, now) && follows(now, box) && follows(box, slot)).toBe(true);

    fill(box, "a".repeat(500));
    expect(within(d).queryByRole("alert")).toBeNull();
    expect(now).not.toHaveAttribute("aria-describedby");
    for (const id of box.getAttribute("aria-describedby")!.split(" ")) {
      expect(
        document.getElementById(id),
        "no description points at a missing element",
      ).not.toBeNull();
    }
    expect(slot.isConnected, "the space stays when the warning goes").toBe(true);
    expect(minHeightPx(slot)).toBeGreaterThanOrEqual(48);
  });
});

describe("AC-127 the engage explanation may move but is never removed (tech lead 2026-12-11)", () => {
  // Whether Engage now is on screen at 320x568 needs real layout: that is the T2 browser check.
  it.each([
    "This is the emergency stop: new entries are blocked.",
    "It never places an order.",
    "Once saved, it stays on after a restart. To turn it off, you type the release phrase.",
    "To save a reason, type it before you press Engage now; Enter in this box does the same.",
    'Blank is saved as "unspecified". If the switch is already saved as on, the first reason is kept.',
    "The reason is recorded in logs and history, so do not type passwords, keys or tokens.",
  ])(
    "ac127 modal_opens_scrolled_to_top: making room for Engage now keeps the text %s",
    async (sentence) => {
      renderApp();
      const { d } = await openEngage();
      const text = (e: Element) => (e.textContent ?? "").replace(/\s+/g, " ");
      const holder = [...elementsIn(d)].filter((e) => text(e).includes(sentence)).at(-1);
      expect(holder, "the sentence is still in the dialog").toBeDefined();
      for (let e: Element | null = holder!; e && e !== d; e = e.parentElement) {
        expect(styleOf(e, "display")).not.toBe("none");
        expect(styleOf(e, "visibility")).not.toBe("hidden");
        expect(e.tagName, "not folded away").not.toBe("DETAILS");
        expect(e).not.toHaveAttribute("hidden");
      }
    },
  );
});

describe("AC-127 release warnings (TS-s50-2)", () => {
  /** Opens the release dialog, then applies the causes in the order given. */
  async function warned(causes: ("long" | "stale")[]) {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const sw = engagedSwitch();
    renderApp();
    const open = await openRelease();
    const atOpen = elementsIn(open.d);
    expect(within(open.d).queryByRole("alert")).toBeNull();
    expect(within(open.d).queryByText(TOO_LONG_PHRASE)).toBeNull();
    expect(within(open.d).queryByText(STALE)).toBeNull();
    for (const cause of causes) {
      if (cause === "long") fill(open.box, "a".repeat(501));
      else {
        sw.count = "boot.2";
        await advance(5_100);
        await within(open.d).findByText(STALE);
      }
    }
    return { ...open, atOpen };
  }

  it.each([
    ["the phrase is too long", ["long"]],
    ["the state changed", ["stale"]],
    ["both, too long first", ["long", "stale"]],
    ["both, state change first", ["stale", "long"]],
  ] as const)("ac127 release_warning_does_not_move_the_buttons when %s", async (_n, causes) => {
    const { d, atOpen, box, cancel, confirm } = await warned([...causes]);
    const texts = causes.map((c) => (c === "long" ? TOO_LONG_PHRASE : STALE));
    // With both causes both texts are there: one warning never replaces the other.
    const slots = texts.map((t) => reservedSlot(d, atOpen, t, box));
    onlyAddedInside(d, atOpen, slots);
    if (slots.length === 2) {
      const room = [...new Set(slots)].reduce((sum, s) => sum + minHeightPx(s), 0);
      expect(room, "room is reserved for both warnings, not one").toBeGreaterThanOrEqual(96);
    }
    expect(cancel.isConnected && confirm.isConnected, "the buttons are the same nodes").toBe(true);
    expect(confirm).toBeDisabled();
  });
});

describe("AC-127 confirm and reason checks are as before", () => {
  it.each(["the bar button", "Ctrl+Shift+K"])(
    "ac127 engage_still_requires_confirm_after_layout_change: %s only opens the dialog",
    async (how) => {
      const sent = recordWrites();
      renderApp();
      const p = await panel();
      await shows(p, "OFF");
      const open = () =>
        how === "the bar button" ? userEvent.click(engageBtn(p)) : Promise.resolve(void hotkey());
      await open();
      expect(within(engageDialog()!).getByRole("button", { name: "Cancel" })).toHaveFocus();
      await userEvent.tab();
      expect(within(engageDialog()!).getByRole("button", { name: "Engage now" })).toHaveFocus();
      await userEvent.click(within(engageDialog()!).getByRole("button", { name: "Cancel" }));
      await open();
      fill(within(engageDialog()!).getByLabelText("Reason (optional)"), "a".repeat(501));
      await userEvent.keyboard("{Escape}");
      expect(engageDialog()).toBeNull();
      await settle();
      expect(sent).toEqual({ engage: [], release: [] });
      await open();
      await userEvent.click(within(engageDialog()!).getByRole("button", { name: "Engage now" }));
      await waitFor(() => expect(sent.engage).toHaveLength(1));
      await settle();
      expect(sent).toEqual({ engage: [{ body: { reason: "" }, csrf: "test-csrf" }], release: [] });
    },
  );

  it.each([
    ["500 bytes is sent as typed", "a".repeat(500), "a".repeat(500), false],
    ["501 bytes is sent blank", "a".repeat(501), "", true],
    ["501 bytes in 251 characters is sent blank", "é".repeat(250) + "a", "", true],
    ["501 bytes in 167 rupee signs is sent blank", "₹".repeat(167), "", true],
  ])(
    "ac127 engage_still_requires_confirm_after_layout_change: %s",
    async (_n, typed, reason, warns) => {
      const sent = recordWrites();
      renderApp();
      const { d, now, box } = await openEngage();
      fill(box, typed);
      expect(within(d).queryByText(TOO_LONG_REASON) !== null).toBe(warns);
      expect(now).toBeEnabled();
      if (warns) {
        expect(now).toHaveAccessibleDescription(TOO_LONG_REASON);
        expect(box).toHaveAccessibleDescription(TOO_LONG_REASON);
      } else {
        expect(box).not.toHaveAccessibleDescription(TOO_LONG_REASON);
      }
      await settle();
      expect(sent.engage).toEqual([]);
      await userEvent.click(now);
      await waitFor(() => expect(sent.engage).toHaveLength(1));
      await settle();
      expect(sent.engage.map((s) => s.body)).toEqual([{ reason }]);
    },
  );

  it("ac127 engage_still_requires_confirm_after_layout_change: only a plain Enter in the box engages, once", async () => {
    const sent = recordWrites();
    renderApp();
    const { box } = await openEngage();
    fill(box, "bad prices");
    for (const init of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }]) {
      fireEvent.keyDown(box, { key: "Enter", ...init });
    }
    await settle();
    expect(sent.engage).toEqual([]);
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(sent.engage).toHaveLength(1));
    await settle();
    expect(sent.engage).toEqual([{ body: { reason: "bad prices" }, csrf: "test-csrf" }]);
  });

  it.each([
    ["a blank phrase", "", null],
    ["spaces only", "    ", null],
    ["over 500 bytes", "é".repeat(251), TOO_LONG_PHRASE],
  ])("ac127 release_confirm_checks_unchanged: %s cannot release", async (_n, phrase, refusal) => {
    const sent = recordWrites();
    engagedSwitch();
    renderApp();
    const { d, box, confirm } = await openRelease();
    fill(box, phrase);
    if (refusal) expect(within(d).getByText(refusal)).toBeVisible();
    else expect(within(d).queryByRole("alert")).toBeNull();
    expect(within(d).queryByText(STALE)).toBeNull();
    expect(confirm).toBeDisabled();
    await userEvent.click(confirm);
    await userEvent.type(box, "{Enter}");
    await settle();
    expect(sent).toEqual({ engage: [], release: [] });
  });

  it("ac127 release_confirm_checks_unchanged: a changed state refuses, also after the state matches again", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const sent = recordWrites();
    const sw = engagedSwitch();
    renderApp();
    const { d, box, confirm } = await openRelease();
    fill(box, "some phrase");
    expect(confirm).toBeEnabled();
    sw.count = "boot.2";
    await advance(5_100);
    expect(await within(d).findByText(STALE)).toBeVisible();
    expect(within(d).queryByText(TOO_LONG_PHRASE)).toBeNull();
    expect(confirm).toBeDisabled();
    sw.count = "boot.1";
    await advance(5_100);
    expect(within(d).getByText(STALE)).toBeVisible();
    expect(confirm).toBeDisabled();
    await userEvent.click(confirm);
    await userEvent.type(box, "{Enter}");
    await advance(100);
    expect(sent.release).toEqual([]);
  });

  it("ac127 release_confirm_checks_unchanged: a good phrase posts once, as typed, with the count shown", async () => {
    const sent = recordWrites();
    engagedSwitch();
    renderApp();
    const { box, confirm } = await openRelease();
    fill(box, " Some Phrase ");
    await userEvent.type(box, "{Enter}");
    await settle();
    expect(sent.release).toEqual([]);
    await userEvent.click(confirm);
    await waitFor(() => expect(sent.release).toHaveLength(1));
    await settle();
    expect(sent).toEqual({
      engage: [],
      release: [{ phrase: " Some Phrase ", engage_count: "boot.1" }],
    });
  });
});

// ---- dialog scroll and focus (TS-s50-3) -----------------------------------------------------------------------------

const SCROLLED = 200;

/**
 * jsdom never scrolls. This stands in for a small screen: focusing a control inside a dialog (without `preventScroll`)
 * scrolls the dialog down to it, as the browser did in TS-s50-3.
 */
function smallScreen() {
  const tops = new WeakMap<Element, number>();
  const proto = HTMLElement.prototype;
  const saved = (["scrollTop", "scrollTo", "scrollIntoView"] as const).map(
    (k) => [k, Object.getOwnPropertyDescriptor(proto, k)] as const,
  );
  Object.defineProperty(proto, "scrollTop", {
    configurable: true,
    get(this: Element) {
      return tops.get(this) ?? 0;
    },
    set(this: Element, v: number) {
      tops.set(this, v);
    },
  });
  Object.defineProperty(proto, "scrollTo", {
    configurable: true,
    value(this: Element, a?: ScrollToOptions | number, y?: number) {
      tops.set(this, typeof a === "object" ? (a.top ?? tops.get(this) ?? 0) : (y ?? 0));
    },
  });
  Object.defineProperty(proto, "scrollIntoView", {
    configurable: true,
    value(this: Element) {
      const box = this.closest('[role="dialog"]');
      if (box && box !== this)
        tops.set(box, this.matches("h2") || this === box.firstElementChild ? 0 : SCROLLED);
    },
  });
  const focus = proto.focus;
  vi.spyOn(proto, "focus").mockImplementation(function (this: HTMLElement, o?: FocusOptions) {
    focus.call(this, o);
    const box = this.closest('[role="dialog"]');
    if (box && box !== this && !o?.preventScroll) tops.set(box, SCROLLED);
  });
  return () => {
    for (const [k, d] of saved) {
      if (d) Object.defineProperty(proto, k, d);
      else delete (proto as unknown as Record<string, unknown>)[k];
    }
  };
}

function Opener({ controls }: { controls: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button onClick={() => setOpen(true)}>Open</button>
      {open && (
        <Modal title="A dialog" onClose={() => setOpen(false)}>
          <p>Text above the first control.</p>
          {controls && <button>First control</button>}
        </Modal>
      )}
    </>
  );
}

describe("AC-127 the dialog opens at its top (TS-s50-3)", () => {
  let restore: () => void;
  beforeEach(() => {
    restore = smallScreen();
  });
  afterEach(() => restore());

  it("ac127 modal_opens_scrolled_to_top: any dialog, with focus on its first control", async () => {
    render(<Opener controls />);
    await userEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(screen.getByRole("button", { name: "First control" })).toHaveFocus();
    expect(screen.getByRole("dialog", { name: "A dialog" }).scrollTop).toBe(0);
  });

  it("ac127 modal_opens_scrolled_to_top: the engage dialog, and a later warning does not move the scroll", async () => {
    renderApp();
    const { d, cancel, box } = await openEngage();
    expect(cancel).toHaveFocus();
    expect(d.scrollTop).toBe(0);
    d.scrollTop = 80; // the owner has scrolled down to the box
    fill(box, "a".repeat(501));
    expect(within(d).getByText(TOO_LONG_REASON)).toBeInTheDocument();
    expect(d.scrollTop).toBe(80);
  });

  it("ac127 modal_opens_scrolled_to_top: the release dialog, and a later warning does not move the scroll", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const sw = engagedSwitch();
    renderApp();
    const { d, box } = await openRelease();
    expect(box).toHaveFocus();
    expect(d.scrollTop).toBe(0);
    d.scrollTop = 80;
    fill(box, "a".repeat(501));
    expect(within(d).getByText(TOO_LONG_PHRASE)).toBeInTheDocument();
    expect(d.scrollTop).toBe(80);
    sw.count = "boot.2"; // a new reading re-renders the dialog
    await advance(5_100);
    expect(await within(d).findByText(STALE)).toBeInTheDocument();
    expect(d.scrollTop).toBe(80);
  });

  it("ac127 modal_opens_scrolled_to_top: the engage confirm above the release dialog", async () => {
    engagedSwitch();
    renderApp();
    const { d, box } = await openRelease();
    hotkey(box);
    expect(engageDialog()!.scrollTop).toBe(0);
    expect(d.isConnected).toBe(true);
  });

  it("ac127 modal_focus_unchanged_by_scroll_fix: into the dialog on open, back to the opener on close", async () => {
    render(<Opener controls />);
    const opener = screen.getByRole("button", { name: "Open" });
    await userEvent.click(opener);
    expect(screen.getByRole("button", { name: "First control" })).toHaveFocus();
    await userEvent.keyboard("{Escape}");
    expect(opener).toHaveFocus();
  });

  it("ac127 modal_focus_unchanged_by_scroll_fix: a dialog with no control takes the focus itself", async () => {
    render(<Opener controls={false} />);
    const opener = screen.getByRole("button", { name: "Open" });
    await userEvent.click(opener);
    expect(screen.getByRole("dialog")).toHaveFocus();
    await userEvent.keyboard("{Escape}");
    expect(opener).toHaveFocus();
  });

  it("ac127 modal_focus_unchanged_by_scroll_fix: release goes back to its Release button", async () => {
    engagedSwitch();
    renderApp();
    const { p, cancel, box } = await openRelease();
    expect(box).toHaveFocus();
    await userEvent.click(cancel);
    expect(within(p).getByRole("button", { name: "Release..." })).toHaveFocus();
  });

  const closings: [string, (d: HTMLElement) => Promise<unknown>, number][] = [
    ["Cancel", (d) => userEvent.click(within(d).getByRole("button", { name: "Cancel" })), 0],
    ["Escape", () => userEvent.keyboard("{Escape}"), 0],
    [
      "Engage now",
      (d) => userEvent.click(within(d).getByRole("button", { name: "Engage now" })),
      1,
    ],
    [
      "Enter in the box",
      (d) => userEvent.type(within(d).getByLabelText("Reason (optional)"), "{Enter}"),
      1,
    ],
  ];

  it.each(closings)(
    "ac127 modal_focus_unchanged_by_scroll_fix: confirm above the order review, closed by %s",
    async (_n, close, engages) => {
      const sent = recordWrites();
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
      approve.focus();
      review.scrollTop = 120;
      hotkey(approve);
      const top = engageDialog()!;
      expect(within(top).getByRole("button", { name: "Cancel" })).toHaveFocus();
      expect(top.scrollTop).toBe(0);
      await close(top);
      expect(engageDialog()).toBeNull();
      expect(review, "focus is on the review box, never on Approve").toHaveFocus();
      expect(review.scrollTop, "the dialog underneath is not opening, so it keeps its place").toBe(
        120,
      );
      await userEvent.keyboard("{Enter}");
      await settle();
      expect(approvals).toBe(0);
      expect(sent.engage).toHaveLength(engages);
    },
  );

  it.each(closings)(
    "ac127 modal_focus_unchanged_by_scroll_fix: confirm above the release dialog, closed by %s",
    async (_n, close, engages) => {
      const sent = recordWrites();
      engagedSwitch();
      renderApp();
      const { d, box } = await openRelease();
      fill(box, "some phrase");
      hotkey(box);
      await close(engageDialog()!);
      expect(engageDialog()).toBeNull();
      expect(d).toHaveFocus();
      await userEvent.keyboard("{Enter}");
      await settle();
      expect(sent.release).toEqual([]);
      expect(sent.engage).toHaveLength(engages);
    },
  );

  it("ac127 modal_focus_unchanged_by_scroll_fix: with nothing under it, the hotkey confirm returns to Engage", async () => {
    renderApp();
    const p = await panel();
    await shows(p, "OFF");
    hotkey();
    await userEvent.keyboard("{Escape}");
    expect(engageBtn(p)).toHaveFocus();
  });
});

// ---- Home at 320 px (TS-s50-4) --------------------------------------------------------------------------------------

describe("AC-127 Home overview on a 320 px screen (TS-s50-4)", () => {
  const long = {
    ...overviewFixture,
    capital: "123456789.00",
    day_pnl: "-12345678.50",
    data_delayed: true,
  };

  async function home() {
    server.use(http.get("/api/v1/overview", () => HttpResponse.json(long)));
    renderApp({ route: "/" });
    const capital = await screen.findByText("Capital", { selector: "dt" });
    await shows(await panel(), "OFF");
    return capital.closest("dl")!;
  }

  it("ac127 home_overview_fits_320px: the figure rows can wrap or shrink", async () => {
    const list = await home();
    const display = styleOf(list, "display") ?? "block";
    if (/grid/.test(display)) {
      const columns =
        styleOf(list, "grid-template-columns") ?? styleOf(list, "grid-template") ?? "";
      // A bare max-content track is as wide as its longest label, whatever the screen.
      const unshrinkable = columns.replace(/(minmax\(\s*0[^,]*,|fit-content\()[^)]*\)/g, "");
      expect(unshrinkable).not.toMatch(/max-content/);
    } else if (/flex/.test(display)) {
      const flow = `${styleOf(list, "flex-wrap")} ${styleOf(list, "flex-flow")} ${styleOf(list, "flex-direction")}`;
      expect(flow).toMatch(/\bwrap\b|column/);
    } else {
      expect(display).toBe("block");
    }
    // `white-space` is inherited, so neither a cell nor anything around the list may forbid wrapping.
    const around: Element[] = [...list.querySelectorAll("dt, dd")];
    for (let n: Element | null = list; n; n = n.parentElement) around.push(n);
    for (const el of around) expect(styleOf(el, "white-space") ?? "normal").not.toBe("nowrap");
  });

  it("ac127 home_overview_fits_320px: nothing is clipped or hidden to make it fit", async () => {
    const list = await home();
    for (let n: Element | null = list; n; n = n.parentElement) {
      for (const property of ["overflow", "overflow-x"]) {
        expect(
          styleOf(n, property) ?? "visible",
          `${n.tagName}.${n.className} ${property}`,
        ).not.toMatch(/hidden|clip/);
      }
    }
    const kept = [
      ...list.closest("section")!.querySelectorAll("h3, h3 *, dl, dl *"),
      screen.getByRole("region", { name: "Kill switch" }).querySelector(".safety-bar")!,
      screen.getByText(DISCLAIMER),
    ];
    for (const el of kept) {
      for (let n: Element | null = el; n; n = n.parentElement) {
        expect(styleOf(n, "display")).not.toBe("none");
        expect(styleOf(n, "visibility")).not.toBe("hidden");
      }
      expect(styleOf(el, "text-overflow")).toBeUndefined();
    }
    // The whole figures are on screen, and a rupee figure is never broken across two lines.
    expect(list.textContent).toContain("₹12,34,56,789.00");
    expect(list.textContent).toContain("-₹1,23,45,678.50");
    expect([...list.querySelectorAll("dt")].map((t) => t.textContent)).toEqual([
      "Capital",
      "Today's profit or loss",
      "Open positions",
      "Ideas to review",
      "As of",
    ]);
    expect(within(list).getByText("As of").nextElementSibling).toHaveTextContent(
      "19 Nov, 10:00 IST",
    );
    expect(screen.getByText("PAPER", { selector: "h3 *" })).toBeInTheDocument();
    for (const money of list.querySelectorAll(".ui-money"))
      expect(styleOf(money, "white-space")).toBe("nowrap");
  });
});
