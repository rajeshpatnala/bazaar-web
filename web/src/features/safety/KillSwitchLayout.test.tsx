import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { EngageDialog } from "./KillSwitchDialogs";

// jsdom lays nothing out, so these pin what keeps a dialog on a 320x568 screen. Real positions are a browser check.
describe("AC-127 dialogs fit a small phone", () => {
  it("keeps only the short first sentence above Engage now", () => {
    render(
      <EngageDialog
        onCancel={vi.fn()}
        onConfirm={vi.fn()}
        notCancelled="Open orders stay open."
        initialReason=""
        returnFocus={() => null}
      />,
    );
    const now = screen.getByRole("button", { name: "Engage now" });
    const above = [...screen.getByRole("dialog").querySelectorAll("p")].filter(
      (p) => now.compareDocumentPosition(p) & Node.DOCUMENT_POSITION_PRECEDING,
    );
    expect(above.map((p) => p.textContent)).toEqual([
      "New entries are blocked; open positions stay open.",
    ]);
    expect(
      screen.getByText(/Open orders stay open\. It never places an order\./),
    ).toBeInTheDocument();
  });

  const here = dirname(fileURLToPath(import.meta.url));
  const css = readFileSync(resolve(here, "../../shared/ui/ui.css"), "utf8");

  it("keeps a warning's margins inside its reserved space, so they cannot push the buttons", () => {
    expect(/^\.safety-warning-slot \{[^}]*\}/m.exec(css)?.[0]).toContain("display: flow-root;");
  });

  it("never makes a dialog taller than the room the backdrop leaves, so its title stays on screen", () => {
    expect(/^\.ui-modal \{[^}]*\}/m.exec(css)?.[0]).toContain("max-height: min(90vh, 100%);");
  });
});
