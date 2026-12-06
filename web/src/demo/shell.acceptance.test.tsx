// Acceptance tests for BZ-LIVE slice 45a: the DEMO banner and the DEMO tag in dialogs (AC-452, 453).
// Flags are stubbed first and the app imported fresh, so it works whether the flag is read at load or at render.
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw/http";
import { afterEach, describe, expect, it, vi } from "vitest";
import { problemFixture } from "../mocks/handlers";
import { server } from "../mocks/server";
import { DISCLAIMER } from "../shared/disclaimer";

const BANNER =
  "DEMO DATA: invented figures. Not market data and not paper results. Nothing here reaches the app's server.";

// Fresh module imports per test: leave room so a failing wait reports its own message.
vi.setConfig({ testTimeout: 15_000 });

async function fresh(flags: { dev: boolean; demo: string }) {
  vi.stubEnv("DEV", flags.dev);
  vi.stubEnv("VITE_DEMO", flags.demo);
  vi.resetModules();
  const { renderApp } = await import("../test/render");
  const { Modal } = await import("../shared/ui/Modal");
  return { renderApp, Modal };
}
const demo = () => fresh({ dev: true, demo: "1" });

const text = (el: Element) => (el.textContent ?? "").replace(/\s+/g, " ").trim();
/** The smallest elements holding the whole banner sentence, even if it is split over child elements. */
function banners(): HTMLElement[] {
  const all = [...document.body.querySelectorAll<HTMLElement>("*")].filter((e) =>
    text(e).includes(BANNER),
  );
  return all.filter((e) => !all.some((o) => o !== e && e.contains(o)));
}

afterEach(() => {
  vi.unstubAllEnvs();
});

async function expectBanner() {
  await waitFor(() => expect(banners()).toHaveLength(1), { timeout: 5_000 });
  const banner = banners()[0]!;
  expect(banner).toBeVisible();
  expect(banner.closest(".shell"), "inside the app shell").not.toBeNull();
  // Beside the disclaimer: outside <main>, so no route, session gate or error boundary can remove it.
  expect(banner.closest("main")).toBeNull();
  expect(within(banner).queryByRole("button")).toBeNull();
  expect(banner.closest("button, a, details, dialog")).toBeNull();
  expect(screen.getByRole("contentinfo")).toHaveTextContent(DISCLAIMER);
}

describe("slice 45a DEMO banner", () => {
  it.each(["/", "/ideas", "/scanner", "/anything/else"])(
    "ac453 demo_banner_on_every_route: %s",
    async (route) => {
      const { renderApp } = await demo();
      renderApp({ route });
      await expectBanner();
    },
  );

  it("ac453 demo_banner_on_every_route: stays when every API call fails", async () => {
    server.use(http.all("/api/*", () => HttpResponse.error()));
    const { renderApp } = await demo();
    renderApp({ route: "/ideas" });
    await expectBanner();
  });

  it("ac453 demo_banner_on_every_route: stays on the session-ended screen", async () => {
    server.use(
      http.get("/api/v1/auth/me", () =>
        HttpResponse.json(problemFixture(401, "unauthenticated"), { status: 401 }),
      ),
    );
    const { renderApp } = await demo();
    renderApp();
    expect(await screen.findByText("Session ended")).toBeVisible();
    await expectBanner();
  });

  it("ac453 the banner cannot be dismissed and adds no button to the shell", async () => {
    const { renderApp } = await demo();
    renderApp();
    await expectBanner();
    await screen.findByText("OFF");
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Engage kill switch",
      "Why is there a kill switch?",
    ]);
    const user = userEvent.setup();
    await user.click(banners()[0]!);
    await user.keyboard("{Escape}");
    await expectBanner();
  });

  it.each([
    ["dev without the flag", { dev: true, demo: "" }],
    ["a production build with VITE_DEMO=1", { dev: false, demo: "1" }],
  ])("ac452 demo_disabled_outside_dev: no banner and no dialog tag in %s", async (_name, flags) => {
    const { renderApp } = await fresh(flags);
    renderApp();
    await screen.findByText("OFF");
    await userEvent.setup().click(screen.getByRole("button", { name: "Engage kill switch" }));
    const dialog = await screen.findByRole("dialog");
    await new Promise((r) => setTimeout(r, 100));
    expect(banners()).toHaveLength(0);
    expect(within(dialog).queryByText("DEMO")).toBeNull();
    expect(document.body.textContent).not.toContain("DEMO");
  });
});

describe("slice 45a DEMO tag in dialogs", () => {
  it("ac453 demo_tag_inside_open_dialog: every Modal shows it, stacked ones too, and it goes with the dialog", async () => {
    const { Modal } = await demo();
    const view = render(
      <>
        <Modal title="First" onClose={() => {}}>
          <p>one</p>
        </Modal>
        <Modal title="Second" onClose={() => {}}>
          <p>two</p>
        </Modal>
      </>,
    );
    for (const name of [/First/, /Second/]) {
      const dialog = screen.getByRole("dialog", { name });
      expect(await within(dialog).findByText("DEMO")).toBeVisible();
    }
    view.unmount();
    expect(screen.queryByText("DEMO")).toBeNull();
  });

  it("ac453 demo_tag_inside_open_dialog: the paper review dialog", async () => {
    const { renderApp } = await demo();
    renderApp({ route: "/ideas" });
    const user = userEvent.setup();
    await user.click((await screen.findAllByRole("button", { name: "Review paper order" }))[0]!);
    const dialog = await screen.findByRole("dialog", { name: /Review paper order/ });
    expect(await within(dialog).findByText("DEMO")).toBeVisible();
  });

  it("ac453 demo_tag_inside_open_dialog: the engage kill switch dialog", async () => {
    const { renderApp } = await demo();
    renderApp();
    await screen.findByText("OFF");
    await userEvent.setup().click(screen.getByRole("button", { name: "Engage kill switch" }));
    const dialog = await screen.findByRole("dialog", { name: /Engage the kill switch/ });
    expect(await within(dialog).findByText("DEMO")).toBeVisible();
  });
});
