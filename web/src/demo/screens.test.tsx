// Slice 45b: today's screens show the demo dataset (AC-458).
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { demoHandlers } from "./handlers";

beforeEach(() => server.resetHandlers(...demoHandlers));

it("the ideas screen shows each demo state", async () => {
  renderApp({ route: "/ideas" });
  const card = async (symbol: string) => within(await screen.findByRole("region", { name: new RegExp(symbol) }));
  expect((await card("RELIANCE")).getByText("₹2,850.00")).toBeInTheDocument();
  expect((await card("HDFCBANK")).getByText("Low evidence")).toBeInTheDocument();
  expect((await card("HINDUNILVR")).getByText("Data delayed")).toBeInTheDocument();
  expect((await card("MARUTI")).getByText("₹12,400.00")).toBeInTheDocument();
});

it("the home screen shows the demo capital, the day's loss and the alarm", async () => {
  renderApp({ route: "/" });
  expect(await screen.findByText("₹1,00,000.00")).toBeInTheDocument();
  expect(screen.getByText(/₹425\.00/)).toBeInTheDocument();
  expect(await screen.findAllByText(/Demo alarm: an invented example/)).not.toHaveLength(0);
});

it("the stale demo idea can be reviewed but not approved", async () => {
  renderApp({ route: "/ideas" });
  const card = await screen.findByRole("region", { name: /HINDUNILVR/ });
  await userEvent.click(within(card).getByRole("button", { name: "Review paper order" }));
  const dialog = await screen.findByRole("dialog", { name: "Review paper order" });
  await within(dialog).findByText(/Stale data: the price is too old/);
  expect(within(dialog).getByRole("button", { name: "Approve paper order" })).toBeDisabled();
});
