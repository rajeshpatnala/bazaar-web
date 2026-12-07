// Acceptance tests for BZ-LIVE slice 45b on the screens, with the demo handlers (AC-458, 462).
// Every wait targets text that only the awaited state renders, never "DEMO" or a dialog's own copy (AC-464):
// `Modal` has no portal, so a region's text also holds the text of a dialog open inside it.
import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { limitProblems } from "./test/checkers";
import { call, get, type Json, PHRASE } from "./test/demo";
import { card, json, openDemo, text } from "./test/screens";

const RESULT = "Not approved. Demo only: nothing was sent or recorded.";

vi.setConfig({ testTimeout: 20_000 });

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

async function fittingSymbol(): Promise<string> {
  for (const idea of (await get("/api/v1/ideas")).ideas as Json[]) {
    if (idea.data_delayed || idea.blocked) continue;
    const { body } = await call("POST", `/api/v1/ideas/${idea.id}/paper-preview`);
    if (body.gate.verdict === "allow" && limitProblems(idea, body).length === 0) return idea.symbol;
  }
  throw new Error("no demo idea is allowed and inside config/risk.toml");
}

describe("slice 45b demo screens", () => {
  it("ac458 the one demo alarm is shown", async () => {
    await openDemo("/");
    expect(
      await screen.findByText("1 alarm needs attention", undefined, { timeout: 5_000 }),
    ).toBeVisible();
    const [alarm] = await json("/api/v1/alarms");
    expect(screen.getByText(alarm.message)).toBeVisible();
  });

  it("ac462 demo_approve_says_nothing_recorded: the review dialog's result", async () => {
    const user = await openDemo("/ideas");
    // A 45d demo idea whose own preview is allowed and inside config/risk.toml (AC-466).
    const idea = await card(await fittingSymbol());
    await user.click(within(idea).getByRole("button", { name: "Review paper order" }));
    const dialog = await screen.findByRole("dialog", { name: /Review paper order/ });
    const approve = await within(dialog).findByRole(
      "button",
      { name: "Approve paper order" },
      { timeout: 5_000 },
    );
    await waitFor(() => expect(approve).toBeEnabled());
    const results = () => within(dialog).queryAllByRole("status").map(text);
    expect(results()).not.toContain(RESULT);
    await user.click(approve);
    // The whole line of the result, which only the answer renders.
    await waitFor(() => expect(results()).toContain(RESULT), { timeout: 5_000 });
    expect(text(document.body)).not.toMatch(/paper order recorded|recorded as a practice order/i);
    expect(within(dialog).queryByRole("button", { name: "Approve paper order" })).toBeNull();
    expect(requests.filter((r) => r.endsWith("/approve"))).toHaveLength(1);
  });

  it("ac458 demo_kill_switch_keeps_state: engage from the panel, see the reason, release", async () => {
    const user = await openDemo("/");
    const panel = await screen.findByRole("region", { name: "Kill switch" }, { timeout: 5_000 });
    await within(panel).findByText("OFF", undefined, { timeout: 5_000 });
    await user.click(within(panel).getByRole("button", { name: "Engage kill switch" }));
    const engageDialog = await screen.findByRole("dialog", { name: /Engage the kill switch/ });
    await user.type(within(engageDialog).getByLabelText("Reason (optional)"), "demo drill 7");
    await user.click(within(engageDialog).getByRole("button", { name: "Engage now" }));
    // "Release..." and the reason line exist only once an engaged state has been read back.
    const releaseButton = await within(panel).findByRole(
      "button",
      { name: "Release..." },
      { timeout: 8_000 },
    );
    expect([...panel.querySelectorAll("p.safety-reason")].map(text)).toContain(
      "Reason: demo drill 7",
    );
    await user.click(releaseButton);
    const releaseDialog = await screen.findByRole("dialog", { name: /Release the kill switch/ });
    await user.type(within(releaseDialog).getByLabelText("Release phrase"), PHRASE);
    await user.click(within(releaseDialog).getByRole("button", { name: "Confirm release" }));
    await within(panel).findByText("OFF", undefined, { timeout: 8_000 });
    expect(within(panel).queryByRole("button", { name: "Release..." })).toBeNull();
    expect(await json("/api/v1/killswitch")).toMatchObject({ engaged: false, reason: null });
  });
});
