import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it } from "vitest";
import { setCsrfToken } from "../api/client";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { demoHandlers } from "./handlers";

const RESULT = "Not approved. Demo only: nothing was sent or recorded.";

beforeEach(() => server.resetHandlers(...demoHandlers));
afterEach(() => setCsrfToken(null));

it("demo_approve_says_nothing_recorded: the dialog result", async () => {
  renderApp({ route: "/ideas" });
  const card = await screen.findByRole("region", { name: /RELIANCE/ });
  await userEvent.click(within(card).getByRole("button", { name: "Review paper order" }));
  const dialog = await screen.findByRole("dialog", { name: "Review paper order" });
  await userEvent.click(await within(dialog).findByRole("button", { name: "Approve paper order" }));
  // Text only the result renders (the banner and the dialog tag also say "DEMO").
  const result = await within(dialog).findByText(RESULT);
  expect(result).toHaveAttribute("role", "status");
  expect(dialog).not.toHaveTextContent("Paper order recorded");
});

it("demo_approve_says_nothing_recorded: the same answer whatever the id, switch or expiry", async () => {
  const approve = async (id: string) => {
    const r = await fetch(new URL(`/api/v1/approvals/${id}/approve`, location.origin), { method: "POST" });
    return [r.status, await r.json()];
  };
  const expected = [200, { status: "rejected", message: "Demo only: nothing was sent or recorded." }];
  expect(await approve("appr-1")).toEqual(expected);
  expect(await approve("unknown-or-expired")).toEqual(expected);
});
