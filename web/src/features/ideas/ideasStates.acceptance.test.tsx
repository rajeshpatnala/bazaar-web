// Acceptance tests for BZ-LIVE slice 35a, the ideas screen states (AC-351, 352, 353, 354, 357, 358).
// Every wait targets text only the awaited state renders ("Blocked", "Login required", ...), never copy already on screen.
// Each negative test is its own guard proof: it fails when the guard it names is removed (AC-358 guard_removed_fails).
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { afterEach, describe, expect, it } from "vitest";
import { ideasFixture } from "../../mocks/ideas";
import { server } from "../../mocks/server";
import { DISCLAIMER } from "../../shared/disclaimer";
import { renderApp } from "../../test/render";
import { ideasQuery } from "./queries";

type J = Record<string, unknown>;
const AS_OF = "2026-11-19T10:00:00+05:30";
const open = (over: J = {}): J => ({ ...ideasFixture[0], ...over });
const blocked = (over: J = {}): J => ({
  id: "idea-blocked",
  symbol: "WIPRO",
  side: "buy",
  entry: "480.00",
  stop: "470.00",
  target: "500.00",
  quantity: null,
  max_loss: null,
  low_evidence: false,
  regime: "Sideways",
  data_delayed: false,
  why: ["An invented reason line."],
  blocked: {
    rule: "G07",
    reason: "The company reports results today, so new entries are blocked.",
  },
  ...over,
});
const answer = (ideas: J[], extra: J = {}) => ({ ideas, as_of: AS_OF, ...extra });
const serve = (body: unknown, status = 200) =>
  server.use(http.get("/api/v1/ideas", () => HttpResponse.json(body as J, { status })));
const previews: string[] = [];
server.events.on("request:start", ({ request }) => {
  if (request.url.endsWith("/paper-preview")) previews.push(request.url);
});
afterEach(() => {
  previews.length = 0;
});
const reviewButtons = () => screen.queryAllByRole("button", { name: "Review paper order" });
const rejected = async () =>
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");

describe("slice 35a blocked idea (AC-351)", () => {
  it("ac351 blocked_idea_shows_no_size: tag, reason with rule, no size, price levels kept", async () => {
    serve(answer([blocked(), open()]));
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Blocked")).toBeInTheDocument();
    const card = screen.getByRole("heading", { level: 3, name: /WIPRO/ })
      .parentElement as HTMLElement;
    const c = within(card);
    expect(
      c.getByText(/The company reports results today, so new entries are blocked\./),
    ).toHaveTextContent(/blocked\.\s*\(rule G07\)/);
    expect(c.queryByText("Quantity")).toBeNull();
    expect(c.queryByText("Max loss")).toBeNull();
    expect(card.textContent).not.toMatch(/shares|₹0\.00|₹0\b/);
    for (const v of ["₹480.00", "₹470.00", "₹500.00"]) expect(c.getByText(v)).toBeInTheDocument();
    // The open idea beside it still shows its size.
    const other = within(
      screen.getByRole("heading", { level: 3, name: /RELIANCE/ }).parentElement as HTMLElement,
    );
    expect(other.getByText("Max loss")).toBeInTheDocument();
    expect(other.getByText("Quantity")).toBeInTheDocument();
  });

  it("ac351 blocked_idea_shows_no_size: the rule and reason are plain text, never markup or a link", async () => {
    serve(
      answer([
        blocked({
          blocked: { rule: "<i>G07</i>", reason: '<a href="https://x.example">go</a> <b>now</b>' },
        }),
      ]),
    );
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Blocked")).toBeInTheDocument();
    const main = screen.getByRole("main");
    expect(main.textContent).toContain('<a href="https://x.example">go</a> <b>now</b>');
    expect(main.textContent).toContain("(rule <i>G07</i>)");
    expect(within(main).queryByRole("link")).toBeNull();
    expect(main.querySelector("a, b, i")).toBeNull();
  });

  it("ac351 blocked_idea_has_no_review: no Review button on the blocked card, one on the open card", async () => {
    serve(answer([blocked(), open()]));
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Blocked")).toBeInTheDocument();
    expect(reviewButtons()).toHaveLength(1);
    const blockedCard = screen.getByRole("heading", { level: 3, name: /WIPRO/ })
      .parentElement as HTMLElement;
    expect(within(blockedCard).queryByRole("button", { name: /Review/ })).toBeNull();
  });

  it.each([
    ["a quantity", { quantity: 5 }],
    ["a zero quantity", { quantity: 0 }],
    ["a max loss", { max_loss: "100.00" }],
    ["an empty rule", { blocked: { rule: "", reason: "A reason." } }],
    ["an empty reason", { blocked: { rule: "G07", reason: "" } }],
    ["a blank reason", { blocked: { rule: "G07", reason: "   " } }],
    ["no reason", { blocked: { rule: "G07" } }],
  ])(
    "ac351 ideas_shape_rejects_sized_blocked_idea: blocked with %s fails the whole answer",
    async (_n, over) => {
      serve(answer([open(), blocked(over)]));
      renderApp({ route: "/ideas" });
      await rejected();
      expect(screen.queryByRole("heading", { level: 3 })).toBeNull(); // no partial render of the good card
      expect(reviewButtons()).toHaveLength(0);
    },
  );

  it.each([
    ["no quantity", { quantity: null }],
    ["a zero quantity", { quantity: 0 }],
    ["a fractional quantity", { quantity: 1.5 }],
    ["a text quantity", { quantity: "20" }],
    ["no max loss", { max_loss: null }],
    ["a max loss without decimals", { max_loss: "1000" }],
    ["a max loss with one decimal", { max_loss: "1000.5" }],
    ["a numeric max loss", { max_loss: 1000 }],
  ])(
    "ac351 ideas_shape_rejects_unsized_open_idea: unblocked with %s fails the whole answer",
    async (_n, over) => {
      serve(answer([open(), open({ id: "idea-x", symbol: "INFY", ...over })]));
      renderApp({ route: "/ideas" });
      await rejected();
      expect(reviewButtons()).toHaveLength(0);
    },
  );
});

describe("slice 35a Review control (AC-352)", () => {
  it("ac352 review_absent_after_idea_becomes_blocked: the latest answer takes the button away", async () => {
    serve(answer([open()]));
    const { client } = renderApp({ route: "/ideas" });
    expect(await screen.findByRole("button", { name: "Review paper order" })).toBeInTheDocument();
    serve(
      answer([
        open({ quantity: null, max_loss: null, blocked: { rule: "G05", reason: "Banned today." } }),
      ]),
    );
    await act(() => client.invalidateQueries({ queryKey: ideasQuery.queryKey }));
    expect(await screen.findByText("Blocked")).toBeInTheDocument();
    expect(reviewButtons()).toHaveLength(0);
  });

  it("ac352 review_absent_after_idea_becomes_blocked: an idea dropped by the latest answer has no button", async () => {
    serve(answer([open(), open({ id: "idea-2", symbol: "INFY" })]));
    const { client } = renderApp({ route: "/ideas" });
    expect(await screen.findByRole("heading", { level: 3, name: /INFY/ })).toBeInTheDocument();
    expect(reviewButtons()).toHaveLength(2);
    serve(answer([open()], { as_of: "2026-11-19T10:05:00+05:30" }));
    await act(() => client.invalidateQueries({ queryKey: ideasQuery.queryKey }));
    await waitFor(() =>
      expect(screen.queryByRole("heading", { level: 3, name: /INFY/ })).toBeNull(),
    );
    expect(reviewButtons()).toHaveLength(1);
  });

  it.each([
    [
      "blocked",
      answer([
        open({ quantity: null, max_loss: null, blocked: { rule: "G05", reason: "Banned." } }),
      ]),
    ],
    ["gone", answer([])],
  ])(
    "ac352 review_click_checks_latest_answer: a click on an idea now %s opens no dialog",
    async (_n, latest) => {
      serve(answer([open()]));
      const { client } = renderApp({ route: "/ideas" });
      const button = await screen.findByRole("button", { name: "Review paper order" });
      // The latest answer lands and the click arrives in the same tick, before the screen redraws.
      act(() => {
        client.setQueryData(ideasQuery.queryKey, latest as never);
        fireEvent.click(button);
      });
      await waitFor(() => expect(reviewButtons()).toHaveLength(0));
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(previews).toEqual([]);
    },
  );

  it("ac352 review_click_checks_latest_answer: an open idea still opens the dialog, which fetches a fresh preview", async () => {
    serve(answer([open()]));
    renderApp({ route: "/ideas" });
    await userEvent.click(await screen.findByRole("button", { name: "Review paper order" }));
    expect(await screen.findByRole("dialog", { name: /Review paper order/ })).toBeInTheDocument();
    await waitFor(() => expect(previews.length).toBeGreaterThanOrEqual(1));
  });

  it("ac352 failed_refetch_keeps_as_of_and_error: last good cards, their As of time and the error note", async () => {
    serve(answer([open()]));
    const { client } = renderApp({ route: "/ideas" });
    expect(await screen.findByText(/As of 19 Nov, 10:00 IST/)).toBeInTheDocument();
    serve({}, 500);
    await act(() => client.refetchQueries({ queryKey: ideasQuery.queryKey }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");
    expect(screen.getByText(/As of 19 Nov, 10:00 IST/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 3, name: /RELIANCE/ })).toBeInTheDocument();
  });

  it("ac352 failed_refetch_keeps_as_of_and_error: no timer, effect or key opens a review", async () => {
    serve(answer([open()]));
    renderApp({ route: "/ideas" });
    await screen.findByRole("button", { name: "Review paper order" });
    await userEvent.keyboard("{Enter}r{Control>}r{/Control}");
    await new Promise((r) => setTimeout(r, 300));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(previews).toEqual([]);
  });
});

describe("slice 35a unavailable and login required (AC-353)", () => {
  const panel = (code: string, reason: string, ideas: J[] = []) =>
    answer(ideas, { unavailable: { code, reason } });

  it("ac353 ideas_login_required_shown: heading, instruction and reason; no cards, no Review, no empty state", async () => {
    serve(panel("kite_login_required", "The daily broker login has ended."));
    renderApp({ route: "/ideas" });
    expect(await screen.findByRole("heading", { name: "Login required" })).toBeInTheDocument();
    expect(screen.getByText(/Log in to Kite again to see today's ideas\./)).toBeInTheDocument();
    expect(screen.getByText(/The daily broker login has ended\./)).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 3 })).toBeNull();
    expect(reviewButtons()).toHaveLength(0);
    expect(screen.queryByText("No high-quality setups today")).toBeNull();
    expect(screen.queryByText("Ideas are not available right now")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("ac353 ideas_unavailable_shows_reason: any other code gets the general heading and the reason only", async () => {
    serve(panel("no_scan", "No scan has finished yet today."));
    renderApp({ route: "/ideas" });
    expect(
      await screen.findByRole("heading", { name: "Ideas are not available right now" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/No scan has finished yet today\./)).toBeInTheDocument();
    expect(screen.queryByText("Login required")).toBeNull();
    expect(screen.queryByText(/Log in to Kite again/)).toBeNull();
    expect(screen.queryByRole("heading", { level: 3 })).toBeNull();
    expect(reviewButtons()).toHaveLength(0);
    expect(screen.queryByText("No high-quality setups today")).toBeNull();
  });

  it("ac353 ideas_unavailable_shows_reason: the reason is text only, no HTML and no link", async () => {
    serve(panel("kite_login_required", '<a href="https://x.example/login">Log in</a>'));
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Login required")).toBeInTheDocument();
    const main = screen.getByRole("main");
    expect(main.textContent).toContain('<a href="https://x.example/login">Log in</a>');
    expect(within(main).queryByRole("link")).toBeNull();
  });

  it.each([
    ["cards", panel("no_scan", "A reason.", [open()])],
    ["an empty code", panel("", "A reason.")],
    ["a blank code", panel("  ", "A reason.")],
    ["an empty reason", panel("no_scan", "")],
    ["a blank reason", panel("kite_login_required", "   ")],
    ["no reason", answer([], { unavailable: { code: "no_scan" } })],
  ])(
    "ac353 ideas_unavailable_with_ideas_is_rejected: unavailable with %s is a shape error",
    async (_n, body) => {
      serve(body);
      renderApp({ route: "/ideas" });
      await rejected();
      expect(screen.queryByText("Login required")).toBeNull();
      expect(screen.queryByText("Ideas are not available right now")).toBeNull();
      expect(reviewButtons()).toHaveLength(0);
    },
  );

  it("ac353 an empty list without `unavailable` stays the existing empty state", async () => {
    serve(answer([]));
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("No high-quality setups today")).toBeInTheDocument();
    expect(screen.queryByText("Login required")).toBeNull();
  });
});

describe("slice 35a stale note (AC-354)", () => {
  const NOTE = /Some prices are delayed, so these figures may be out of date\./;

  it("ac354 ideas_stale_note_shown: note with the As of time, and the delayed card keeps its tag", async () => {
    serve(answer([open(), open({ id: "idea-2", symbol: "INFY", data_delayed: true })]));
    renderApp({ route: "/ideas" });
    const note = await screen.findByText(NOTE);
    // The note sits above the cards and carries the answer's own As of time (in it or beside it).
    expect(note.parentElement?.textContent).toMatch(/As of 19 Nov, 10:00 IST/);
    expect(screen.getAllByText("Data delayed")).toHaveLength(1);
    const infy = within(
      screen.getByRole("heading", { level: 3, name: /INFY/ }).parentElement as HTMLElement,
    );
    expect(infy.getByText("Data delayed")).toBeInTheDocument();
  });

  it("ac354 ideas_stale_note_shown: one delayed idea among many is enough, and all delayed shows it once", async () => {
    serve(
      answer([
        open({ data_delayed: true }),
        open({ id: "idea-2", symbol: "INFY", data_delayed: true }),
      ]),
    );
    renderApp({ route: "/ideas" });
    expect(await screen.findAllByText(NOTE)).toHaveLength(1);
    expect(screen.getAllByText("Data delayed")).toHaveLength(2);
  });

  it("ac354 ideas_stale_note_absent_when_fresh: no delayed idea, no note", async () => {
    serve(answer([open(), open({ id: "idea-2", symbol: "INFY" })]));
    renderApp({ route: "/ideas" });
    expect(await screen.findByRole("heading", { level: 3, name: /INFY/ })).toBeInTheDocument();
    expect(screen.queryByText(NOTE)).toBeNull();
    expect(screen.queryByText("Data delayed")).toBeNull();
  });

  it("ac354 the browser computes no age: an old as_of with nothing delayed shows no note", async () => {
    serve(answer([open()], { as_of: "2020-01-01T10:00:00+05:30" }));
    renderApp({ route: "/ideas" });
    expect(await screen.findByText(/As of 01 Jan, 10:00 IST/)).toBeInTheDocument();
    expect(screen.queryByText(NOTE)).toBeNull();
  });
});

describe("slice 35a wording and disclaimer (AC-357)", () => {
  const states: [string, unknown][] = [
    ["blocked", answer([blocked(), open()])],
    [
      "login required",
      answer([], { unavailable: { code: "kite_login_required", reason: "The login has ended." } }),
    ],
    ["unavailable", answer([], { unavailable: { code: "no_scan", reason: "No scan yet." } })],
    ["stale", answer([open({ data_delayed: true })])],
  ];
  it.each(states)("ac357 new_states_keep_disclaimer: %s", async (name, body) => {
    serve(body);
    renderApp({ route: "/ideas" });
    const awaited = {
      blocked: "Blocked",
      "login required": "Login required",
      unavailable: "Ideas are not available right now",
      stale: "Some prices are delayed, so these figures may be out of date.",
    }[name] as string;
    await screen.findByText(new RegExp(awaited.replace(/[.]/g, "\\.")));
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
    // New copy never uses certainty words or calls a figure a result or advice.
    expect(screen.getByRole("main").textContent).not.toMatch(
      /guaranteed|\bsure\b|risk-free|\badvice\b/i,
    );
  });
});
