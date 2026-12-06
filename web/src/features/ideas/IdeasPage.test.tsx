import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { DISCLAIMER } from "../../shared/disclaimer";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";

describe("Ideas page", () => {
  it("shows cards with every field, badges and a Why panel", async () => {
    renderApp({ route: "/ideas" });
    const card = await screen.findByRole("region", { name: /RELIANCE/ });
    expect(within(card).getByText("Buy")).toBeInTheDocument();
    expect(within(card).getByText("₹2,850.00")).toBeInTheDocument();
    expect(within(card).getByText("₹2,800.00")).toBeInTheDocument();
    expect(within(card).getByText("₹2,950.00")).toBeInTheDocument();
    expect(within(card).getByText("₹1,000.00")).toBeInTheDocument();
    const why = within(card).getByRole("button", { name: "Why this idea?" });
    await userEvent.click(why);
    expect(within(card).getByText(/price has been moving up/)).toBeVisible();
    const low = screen.getByRole("region", { name: /TCS/ });
    expect(within(low).getByText("Sell")).toBeInTheDocument();
    expect(within(low).getByText("Low evidence")).toBeInTheDocument();
    expect(within(low).getByText("Data delayed")).toBeInTheDocument();
    expect(within(low).getByText(/Market: Sideways/)).toBeInTheDocument();
  });

  it("never uses certainty words and keeps the disclaimer", async () => {
    renderApp({ route: "/ideas" });
    await screen.findByRole("region", { name: /RELIANCE/ });
    const main = screen.getByRole("main");
    expect(main.textContent).not.toMatch(/\b(will|guaranteed|sure)\b/i);
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
  });

  it("shows the empty state", async () => {
    server.use(
      http.get("/api/v1/ideas", () =>
        HttpResponse.json({ ideas: [], as_of: "2026-11-19T10:00:00+05:30" }),
      ),
    );
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("No high-quality setups today")).toBeInTheDocument();
  });

  it("shows loading then an error with retry", async () => {
    server.use(http.get("/api/v1/ideas", () => new HttpResponse(null, { status: 500 })));
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Loading ideas...")).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");
    server.use(
      http.get("/api/v1/ideas", () =>
        HttpResponse.json({ ideas: [], as_of: "2026-11-19T10:00:00+05:30" }),
      ),
    );
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("No high-quality setups today")).toBeInTheDocument();
  });

  it("shows the as-of time in IST", async () => {
    renderApp({ route: "/ideas" });
    expect(await screen.findByText(/As of 19 Nov, 10:00 IST/)).toBeInTheDocument();
  });

  it("treats a wrongly shaped response as an error", async () => {
    server.use(http.get("/api/v1/ideas", () => HttpResponse.json({ nope: true })));
    renderApp({ route: "/ideas" });
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");
  });
});

const AS_OF = "2026-11-19T10:00:00+05:30";
const open = {
  id: "i1",
  symbol: "AAA",
  side: "buy",
  entry: "100.00",
  stop: "95.00",
  target: "110.00",
  quantity: 4,
  max_loss: "20.00",
  low_evidence: false,
  regime: "Sideways",
  data_delayed: false,
  why: ["Because."],
};
const blocked = {
  ...open,
  id: "i2",
  symbol: "BBB",
  quantity: null,
  max_loss: null,
  blocked: { rule: "G07", reason: "Results today <b>x</b>" },
};
const serve = (body: Record<string, unknown>) =>
  server.use(http.get("/api/v1/ideas", () => HttpResponse.json(body)));

describe("Ideas page states (slice 35a)", () => {
  it("blocked_idea_shows_no_size, blocked_idea_has_no_review", async () => {
    serve({ ideas: [open, blocked], as_of: AS_OF });
    renderApp({ route: "/ideas" });
    const card = await screen.findByRole("region", { name: /BBB/ });
    expect(within(card).getByText("Blocked")).toBeInTheDocument();
    expect(card.textContent).toContain("Results today <b>x</b> (rule G07)");
    expect(within(card).queryByText("Quantity")).toBeNull();
    expect(within(card).queryByText("Max loss")).toBeNull();
    expect(within(card).queryByRole("button", { name: "Review paper order" })).toBeNull();
    expect(within(card).getByText("₹95.00")).toBeInTheDocument();
    const other = screen.getByRole("region", { name: /AAA/ });
    expect(within(other).getByRole("button", { name: "Review paper order" })).toBeInTheDocument();
  });

  it.each([
    ["sized blocked idea", { ...blocked, quantity: 3 }],
    ["blocked with max loss", { ...blocked, max_loss: "0.00" }],
    ["empty rule", { ...blocked, blocked: { rule: "", reason: "r" } }],
    ["empty reason", { ...blocked, blocked: { rule: "G07", reason: " " } }],
    ["open without quantity", { ...open, quantity: null }],
    ["open with zero quantity", { ...open, quantity: 0 }],
    ["open without max loss", { ...open, max_loss: null }],
    ["open with 1-decimal max loss", { ...open, max_loss: "20.0" }],
  ])("ideas_shape_rejects %s", async (_n, idea) => {
    serve({ ideas: [idea], as_of: AS_OF });
    renderApp({ route: "/ideas" });
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");
    expect(screen.queryByRole("region", { name: /AAA|BBB/ })).toBeNull();
  });

  it("ideas_login_required_shown: no cards, no review, no empty state, reason as text", async () => {
    serve({
      ideas: [],
      as_of: AS_OF,
      unavailable: { code: "kite_login_required", reason: "Ended <a href=x>now</a>" },
    });
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Login required")).toBeInTheDocument();
    expect(screen.getByText("Log in to Kite again to see today's ideas.")).toBeInTheDocument();
    expect(screen.getByText("Ended <a href=x>now</a>")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "now" })).toBeNull();
    expect(screen.queryByText("No high-quality setups today")).toBeNull();
    expect(screen.queryByRole("button", { name: "Review paper order" })).toBeNull();
    expect(screen.getByText(DISCLAIMER)).toBeVisible();
  });

  it("ideas_unavailable_shows_reason for another code", async () => {
    serve({ ideas: [], as_of: AS_OF, unavailable: { code: "no_scan", reason: "No scan yet." } });
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Ideas are not available right now")).toBeInTheDocument();
    expect(screen.getByText("No scan yet.")).toBeInTheDocument();
    expect(screen.queryByText("Login required")).toBeNull();
  });

  it.each([
    [
      "cards listed",
      { ideas: [open], as_of: AS_OF, unavailable: { code: "no_scan", reason: "r" } },
    ],
    ["empty code", { ideas: [], as_of: AS_OF, unavailable: { code: "", reason: "r" } }],
    ["empty reason", { ideas: [], as_of: AS_OF, unavailable: { code: "no_scan", reason: "" } }],
  ])("ideas_unavailable_with_ideas_is_rejected: %s", async (_n, body) => {
    serve(body);
    renderApp({ route: "/ideas" });
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");
  });

  it("ideas_stale_note_shown when any idea is delayed", async () => {
    serve({ ideas: [{ ...open, data_delayed: true }], as_of: AS_OF });
    renderApp({ route: "/ideas" });
    expect(
      await screen.findByText("Some prices are delayed, so these figures may be out of date."),
    ).toBeInTheDocument();
    expect(screen.getByText("Data delayed")).toBeInTheDocument();
    expect(screen.getByText(/As of 19 Nov, 10:00 IST/)).toBeInTheDocument();
  });

  it("ideas_stale_note_absent_when_fresh", async () => {
    serve({ ideas: [open], as_of: AS_OF });
    renderApp({ route: "/ideas" });
    await screen.findByRole("region", { name: /AAA/ });
    expect(screen.queryByText(/Some prices are delayed/)).toBeNull();
  });

  it("review_click_checks_latest_answer: a now-blocked idea opens no dialog", async () => {
    serve({ ideas: [open], as_of: AS_OF });
    const { client } = renderApp({ route: "/ideas" });
    const button = await screen.findByRole("button", { name: "Review paper order" });
    // The cache changes under the old button; the click still looks the idea up in the latest answer.
    client.setQueryData(["ideas"], { ideas: [{ ...blocked, id: "i1" }], as_of: AS_OF });
    button.click(); // the old button, clicked before React drops it
    await expect(screen.findByRole("dialog", {}, { timeout: 400 })).rejects.toThrow();
  });

  it("review_absent_after_idea_becomes_blocked, and failed_refetch_keeps_as_of_and_error", async () => {
    serve({ ideas: [open], as_of: AS_OF });
    const { client } = renderApp({ route: "/ideas" });
    await screen.findByRole("button", { name: "Review paper order" });
    serve({ ideas: [{ ...blocked, id: "i1", symbol: "AAA" }], as_of: AS_OF });
    await client.refetchQueries({ queryKey: ["ideas"] });
    expect(await screen.findByText("Blocked")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Review paper order" })).toBeNull();
    server.use(http.get("/api/v1/ideas", () => new HttpResponse(null, { status: 500 })));
    await client.refetchQueries({ queryKey: ["ideas"] });
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load ideas.");
    expect(screen.getByText(/As of 19 Nov, 10:00 IST/)).toBeInTheDocument();
    expect(screen.getByRole("region", { name: /AAA/ })).toBeInTheDocument();
  });
});
