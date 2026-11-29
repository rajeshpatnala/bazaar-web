import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw/http";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { problemFixture } from "../mocks/handlers";
import { server } from "../mocks/server";
import { DISCLAIMER } from "../shared/disclaimer";
import { Modal } from "../shared/ui/Modal";
import { renderApp } from "../test/render";
import { demoHandlers } from "./handlers";

const TEXT =
  "DEMO DATA: invented figures. Not market data and not paper results. Nothing here reaches the app's server.";

/** The banner beside the disclaimer, outside the page and its error boundary, with nothing to dismiss it. */
function expectBanner() {
  const banner = screen.getByText(TEXT);
  expect(banner).toBeVisible();
  expect(banner.querySelector("button, a, input")).toBeNull();
  const disclaimer = screen.getByRole("contentinfo");
  expect(disclaimer).toHaveTextContent(DISCLAIMER);
  expect(banner.nextElementSibling).toBe(disclaimer);
  expect(banner.closest("main")).toBeNull();
}

afterEach(() => vi.unstubAllEnvs());

describe("demo labels", () => {
  beforeEach(() => {
    vi.stubEnv("VITE_DEMO", "1");
    server.resetHandlers(...demoHandlers);
  });

  it.each(["/", "/ideas", "/nope", "/anything/else"])("demo_banner_on_every_route: %s", async (route) => {
    renderApp({ route });
    await screen.findByRole("button", { name: "Engage kill switch" });
    expectBanner();
  });

  it("keeps the banner when the session has ended", async () => {
    server.use(
      http.get("/api/v1/auth/me", () => HttpResponse.json(problemFixture(401, "unauthenticated"), { status: 401 })),
    );
    renderApp({ route: "/ideas" });
    expect(await screen.findByText("Session ended")).toBeVisible();
    expectBanner();
  });

  it("demo_tag_inside_open_dialog", async () => {
    renderApp();
    await userEvent.click(await screen.findByRole("button", { name: "Engage kill switch" }));
    const dialog = screen.getByRole("dialog", { name: "Engage the kill switch" });
    expect(within(dialog).getByText("DEMO")).toBeVisible();
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByText("DEMO")).toBeNull();
  });

  it("tags every dialog, since the tag is part of Modal", () => {
    render(
      <>
        <Modal title="One" onClose={() => {}}>
          a
        </Modal>
        <Modal title="Two" onClose={() => {}}>
          b
        </Modal>
      </>,
    );
    const dialogs = screen.getAllByRole("dialog");
    expect(dialogs).toHaveLength(2);
    for (const dialog of dialogs) expect(within(dialog).getByText("DEMO")).toBeVisible();
  });
});

describe("outside demo mode", () => {
  it.each<[string, { VITE_DEMO?: string; DEV?: boolean }]>([
    ["no flag", {}],
    ["the flag outside dev", { VITE_DEMO: "1", DEV: false }],
  ])("shows no banner and no dialog tag with %s", async (_name, flags) => {
    for (const [key, value] of Object.entries(flags)) vi.stubEnv(key as "DEV", value as boolean);
    renderApp();
    await userEvent.click(await screen.findByRole("button", { name: "Engage kill switch" }));
    expect(within(screen.getByRole("dialog")).queryByText("DEMO")).toBeNull();
    expect(screen.queryByText(/DEMO DATA/)).toBeNull();
  });
});

describe("demo code stays out of features", () => {
  const files = (readdirSync("src", { recursive: true }) as string[])
    .map((f) => join("src", f))
    .filter((f) => /\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f) && !f.startsWith(join("src", "demo")));

  it("only the shell, Modal and main.tsx read demo state", () => {
    const readers = files.filter((f) => /VITE_DEMO|\/demo\/|demoEnabled|startMode/.test(readFileSync(f, "utf8")));
    expect(readers.sort()).toEqual(["src/app/AppShell.tsx", "src/main.tsx", "src/shared/ui/Modal.tsx"]);
  });

  it("only main.tsx loads the demo worker, and only by dynamic import", () => {
    for (const f of files) expect(readFileSync(f, "utf8")).not.toMatch(/from\s+"[./]*demo\/(worker|handlers)"/);
    expect(readFileSync("src/main.tsx", "utf8")).toContain('await import("./demo/worker")');
  });
});
