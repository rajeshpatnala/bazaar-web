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
  // The Approve button exists only once the preview has arrived.
  const approve = await within(dialog).findByRole(
    "button",
    { name: "Approve paper order" },
    { timeout: 5_000 },
  );
  return { dialog, approve };
}

it("ac466 the delayed idea's dialog says why and keeps Approve disabled", async () => {
  const { dialog, approve } = await review("HDFCBANK");
  expect(text(dialog)).toContain("not passed");
  expect(within(dialog).getByRole("listitem")).toHaveTextContent(/delayed/);
  expect(approve).toBeDisabled();
});

it("ac466 the low-evidence idea's dialog shows its own figures and label", async () => {
  const { dialog, approve } = await review("INFY");
  expect(within(dialog).getByText("Low evidence")).toBeVisible();
  expect(text(dialog)).toContain("INFY (Sell)");
  await waitFor(() => expect(approve).toBeEnabled());
});

it("ac466 an idea with enough evidence has no low-evidence label in its dialog", async () => {
  const { dialog, approve } = await review("MARUTI");
  expect(within(dialog).queryByText("Low evidence")).toBeNull();
  expect(text(dialog)).toContain("MARUTI (Buy)");
  await waitFor(() => expect(approve).toBeEnabled());
});
