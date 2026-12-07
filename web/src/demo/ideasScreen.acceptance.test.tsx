// Acceptance tests for BZ-LIVE slice 45d on the ideas screen, with the demo handlers (AC-458, 466).
// Every wait targets text that only the awaited state renders, never "DEMO" or a dialog's own copy (AC-464).
import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { DELAY_REASON } from "./test/checkers";
import { type Json } from "./test/demo";
import { card, json, openDemo, text } from "./test/screens";

const SYMBOLS = ["RELIANCE", "HDFCBANK", "INFY", "HINDUNILVR", "MARUTI", "TCS"];

vi.setConfig({ testTimeout: 30_000 });

let requests: string[] = [];
const record = ({ request }: { request: Request }) => {
  requests.push(`${request.method} ${new URL(request.url).pathname}`);
};
beforeEach(() => {
  requests = [];
  server.events.on("request:start", record);
});
afterEach(() => {
  server.events.removeListener("request:start", record);
  vi.unstubAllEnvs();
});

type User = Awaited<ReturnType<typeof openDemo>>;

const ideas = async (): Promise<Json[]> => (await json("/api/v1/ideas")).ideas;

/** Opens the review dialog of one idea and waits for its loaded preview. */
async function review(user: User, symbol: string) {
  const idea = await card(symbol);
  await user.click(within(idea).getByRole("button", { name: "Review paper order" }));
  const dialog = await screen.findByRole("dialog", { name: /Review paper order/ });
  // "Safety checks:" exists only once a preview has been read.
  await within(dialog).findByText(/Safety checks:/, undefined, { timeout: 5_000 });
  return dialog;
}
const safety = (dialog: HTMLElement) => text(within(dialog).getByText(/Safety checks:/));
const figure = (dialog: HTMLElement, term: string) =>
  within(dialog).getByText(term, { selector: "dt" }).nextElementSibling as HTMLElement;
async function close(user: User, dialog: HTMLElement) {
  await user.click(within(dialog).getByRole("button", { name: "Not now" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
}

describe("slice 45d demo screens", () => {
  it("ac458 demo_dataset_covers_every_state: the ideas screen shows all five symbols and every state", async () => {
    await openDemo("/ideas");
    for (const s of SYMBOLS) expect(await card(s)).toBeVisible();
    for (const idea of await ideas()) {
      const shown = within(await card(idea.symbol));
      expect(shown.queryByText("Low evidence") !== null, idea.symbol).toBe(idea.low_evidence);
      expect(shown.queryByText("Data delayed") !== null, idea.symbol).toBe(idea.data_delayed);
    }
    expect(screen.getAllByText("Low evidence").length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText("Data delayed").length).toBeGreaterThanOrEqual(1);
  });

  it("ac466 demo_allowed_ideas_fit_risk_limits: each dialog shows its own idea, its evidence and its verdict", async () => {
    const user = await openDemo("/ideas");
    let delayed = 0;
    let passed = 0;
    for (const idea of await ideas()) {
      if (idea.blocked) continue; // a blocked idea has no Review button (AC-351)
      const dialog = await review(user, idea.symbol);
      expect(text(figure(dialog, "Instrument")), idea.symbol).toContain(
        `${idea.symbol} (${idea.side === "buy" ? "Buy" : "Sell"})`,
      );
      expect(within(dialog).queryByText("Low evidence") !== null, idea.symbol).toBe(
        idea.low_evidence,
      );
      expect(text(figure(dialog, "Quantity")), idea.symbol).toMatch(
        new RegExp(`^${idea.quantity} shares?$`),
      );
      // So a disabled button below is the verdict's doing, not an expired preview's.
      expect(within(dialog).queryByText(/figures have expired/), idea.symbol).toBeNull();
      const approve = within(dialog).getByRole("button", { name: "Approve paper order" });
      if (idea.data_delayed) {
        delayed += 1;
        expect(safety(dialog), idea.symbol).toBe("Safety checks: not passed");
        expect(approve, idea.symbol).toBeDisabled();
        const reasons = within(dialog).getAllByRole("listitem").map(text);
        expect(
          reasons.some((r) => DELAY_REASON.test(r)),
          `${idea.symbol}: ${reasons.join(" | ")}`,
        ).toBe(true);
        await user.click(approve);
      } else if (safety(dialog) === "Safety checks: passed") {
        passed += 1;
        await waitFor(() => expect(approve).toBeEnabled());
      } else {
        expect(approve, idea.symbol).toBeDisabled();
      }
      await close(user, dialog);
    }
    expect(delayed).toBeGreaterThan(0);
    expect(passed).toBeGreaterThan(0);
    expect(requests.filter((r) => r.endsWith("/approve"))).toEqual([]);
  });
});
