// LIVE slice 43b, AC-432 and AC-434 together: the real kill switch panel over the demo handlers.
import { afterEach, expect, it, vi } from "vitest";
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { setCsrfToken } from "../api/client";
import { renderApp } from "../test/render";
import { PHRASE } from "./test/demo";
import { engage, loadDemo, state } from "./test/killSwitch";

afterEach(() => {
  vi.useRealTimers();
  setCsrfToken(null);
});

it("ac434 ac432 demo screen: an engage while the dialog is open disables Confirm; a new dialog releases", async () => {
  await loadDemo();
  await engage("demo drill");
  vi.useFakeTimers({ shouldAdvanceTime: true });
  renderApp();
  const panel = await screen.findByRole("region", { name: "Kill switch" });
  const open = async () => {
    await userEvent.click(await within(panel).findByRole("button", { name: "Release..." }));
    const d = await screen.findByRole("dialog");
    await userEvent.type(within(d).getByLabelText("Release phrase"), PHRASE);
    return { d, confirm: within(d).getByRole("button", { name: "Confirm release" }) };
  };

  const first = await open();
  expect(first.confirm).toBeEnabled();
  await engage("again"); // same saved reason, new count
  await act(() => vi.advanceTimersByTimeAsync(5_100));
  await waitFor(() => expect(first.confirm).toBeDisabled());
  await userEvent.click(within(first.d).getByRole("button", { name: "Cancel" }));

  await userEvent.click((await open()).confirm);
  await waitFor(() => expect(within(panel).getByText("OFF")).toBeVisible());
  expect((await state()).engaged).toBe(false);
});
