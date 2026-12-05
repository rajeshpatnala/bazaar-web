// Slice 45d (AC-466): what the review dialog does with the demo previews.
import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { card, openDemo, text } from "./test/screens";

vi.setConfig({ testTimeout: 20_000 });
afterEach(() => vi.unstubAllEnvs());

async function review(symbol: string) {
  const user = await openDemo("/ideas");
  await user.click(within(await card(symbol)).getByRole("button", { name: "Review paper order" }));
  const dialog = await screen.findByRole("dialog", { name: /Review paper order/ });
  // "Safety checks:" is rendered only once the preview has arrived.
  await within(dialog).findByText(/Safety checks:/, undefined, { timeout: 5_000 });
  const approve = within(dialog).getByRole("button", { name: "Approve paper order" });
  return { dialog, approve };
}

it.each([
  ["HDFCBANK", "Buy", false, /delayed/],
  ["INFY", "Sell", true, /Evidence bar \(G01\)/],
  ["MARUTI", "Buy", false, null],
])("ac466 the %s (%s) dialog shows its evidence and verdict", async (symbol, side, low, rule) => {
  const { dialog, approve } = await review(symbol);
  expect(text(dialog)).toContain(`${symbol} (${side})`);
  if (low) expect(within(dialog).getByText("Low evidence")).toBeVisible();
  else expect(within(dialog).queryByText("Low evidence")).toBeNull();
  if (!rule) return waitFor(() => void expect(approve).toBeEnabled());
  expect(text(dialog)).toContain("not passed");
  expect(within(dialog).getByRole("listitem")).toHaveTextContent(rule);
  expect(approve).toBeDisabled();
});
