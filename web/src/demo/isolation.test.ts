import { readdirSync, readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";

// MSW's "error" setting lets asset-looking paths through, so only the catch-all stops these.
it("demo_unknown_route_never_passes_through: asset-looking server paths", async () => {
  server.resetHandlers(...demoHandlers);
  for (const path of ["/api/v1/export.json", "/auth/x.js"])
    expect((await fetch(new URL(path, location.origin))).status).toBe(501);
});

it("no feature code reads the demo state", () => {
  const readers = readdirSync("src", { recursive: true, encoding: "utf8" })
    .filter((f) => /\.tsx?$/.test(f) && !/^demo\/|\.test\./.test(f))
    .filter((f) =>
      /VITE_DEMO|\/demo\/|demoEnabled|startMode/.test(readFileSync(`src/${f}`, "utf8")),
    );
  expect(readers.sort()).toEqual(["app/AppShell.tsx", "main.tsx", "shared/ui/Modal.tsx"]);
});
