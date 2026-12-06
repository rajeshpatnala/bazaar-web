import { afterEach, describe, expect, it, vi } from "vitest";
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { setCsrfToken } from "../../api/client";
import { DISCLAIMER } from "../../shared/disclaimer";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";

vi.mock("./AlarmsBanner", () => ({
  AlarmsBanner: (): never => {
    throw new Error("banner boom");
  },
}));

afterEach(() => {
  vi.restoreAllMocks();
  setCsrfToken(null);
});

describe("a crashing alarms banner", () => {
  it("says alarms are unknown and leaves Engage usable and the disclaimer visible", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    let posts = 0;
    server.use(
      http.post("/api/v1/killswitch/engage", () => {
        posts += 1;
        return HttpResponse.error();
      }),
    );
    renderApp({ route: "/nope" });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Alarms unknown. The alarm list cannot be shown, so do not assume all is well.",
    );
    expect(screen.getByRole("contentinfo")).toHaveTextContent(DISCLAIMER);
    const panel = screen.getByRole("region", { name: "Kill switch" });
    await userEvent.click(within(panel).getByRole("button", { name: "Engage kill switch" }));
    await userEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "Engage now" }),
    );
    await waitFor(() => expect(posts).toBe(1));
  });
});
