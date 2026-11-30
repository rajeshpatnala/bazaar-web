// Screen helpers shared by the slice 45b, 45d and 45e screen tests.
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { vi } from "vitest";
import { server } from "../../mocks/server";

export async function openDemo(route: string) {
  vi.stubEnv("DEV", true);
  vi.stubEnv("VITE_DEMO", "1");
  vi.resetModules();
  const { demoHandlers } = await import("../handlers");
  server.resetHandlers(...demoHandlers);
  const { renderApp } = await import("../../test/render");
  renderApp({ route });
  return userEvent.setup();
}
export const json = async (path: string) => (await fetch(new URL(path, location.origin))).json();
export const text = (el: Element) => (el.textContent ?? "").replace(/\s+/g, " ").trim();
export const card = async (symbol: string) => {
  const heading = await screen.findByRole(
    "heading",
    { level: 3, name: new RegExp(symbol) },
    { timeout: 5_000 },
  );
  return heading.parentElement as HTMLElement;
};
