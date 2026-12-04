// Acceptance tests for BZ-LIVE slice 45e on the screens, with the demo handlers (AC-458, 467).
// Every wait targets text only the awaited state renders (AC-464).
import { screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { card, json, openDemo, text } from "./test/screens";

const DELAYED = "The data is delayed, so this order cannot be approved.";
const wait = { timeout: 5_000 };

vi.setConfig({ testTimeout: 20_000 });

afterEach(() => {
  server.events.removeAllListeners();
  vi.unstubAllEnvs();
});

describe("slice 45e demo screens", () => {
  it("ac458 the home screen shows the demo overview's own figures", async () => {
    await openDemo("/");
    expect(
      await screen.findByRole("heading", { name: /Practice account/ }, wait),
    ).toBeVisible();
    const overview = await json("/api/v1/overview");
    const { formatInr } = await import("../shared/lib/format-inr");
    const figure = (label: string) =>
      text(screen.getByText(label, { selector: "dt" }).nextElementSibling!);
    expect(figure("Capital")).toBe(formatInr(overview.capital));
    expect(figure("Today's profit or loss")).toBe(formatInr(overview.day_pnl));
    expect(figure("Open positions")).toBe(String(overview.open_positions));
    expect(figure("Ideas to review")).toBe(String(overview.ideas_today));
    expect(screen.queryByText("Could not load the overview.")).toBeNull();
  });

  it("ac467 demo_stale_preview_is_blocked: an otherwise allowed idea cannot be approved on screen", async () => {
    const user = await openDemo("/ideas");
    const { demoHandlers } = await import("./handlers");
    const { applyScenario } = await import("./scenario");
    server.resetHandlers(...applyScenario("stale", demoHandlers));
    const approvals: string[] = [];
    server.events.on("request:start", ({ request }) => {
      if (request.url.endsWith("/approve")) approvals.push(request.url);
    });
    const idea = await card("RELIANCE");
    await user.click(within(idea).getByRole("button", { name: "Review paper order" }));
    const dialog = await screen.findByRole("dialog", { name: /Review paper order/ });
    // Only the answered preview renders its reason.
    expect(await within(dialog).findByText(DELAYED, undefined, wait)).toBeVisible();
    const approve = within(dialog).getByRole("button", { name: "Approve paper order" });
    expect(approve).toBeDisabled();
    await user.click(approve);
    expect(approvals).toEqual([]);
  });
});
