// @vitest-environment node
// Acceptance tests for BZ-LIVE slice 49 (AC-491, AC-494): the tidy points that can be read from the files.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (p: string) => readFileSync(p, "utf8");

describe("slice 49 tidy", () => {
  it("ac494 demo_handlers_header_lists_every_route_group: ideas, paper preview, approve, kill switch and alarm", () => {
    const header = /^\/\*\*[\s\S]*?\*\//.exec(read("src/demo/handlers.ts"))?.[0] ?? "";
    for (const [name, re] of [
      ["ideas", /\bideas\b/i],
      ["paper preview", /preview/i],
      ["approve", /approve/i],
      ["kill switch", /kill\s*switch/i],
      ["alarm", /alarm/i],
    ] as const)
      expect(header, name).toMatch(re);
  });

  it("ac494 demo_expire_does_not_slide: named so, with its description after the name", () => {
    const files = [
      "scenarioStale.acceptance.test.ts",
      "overview.test.tsx",
      "overview.acceptance.test.ts",
      "scenario.acceptance.test.ts",
    ];
    const hits = files.flatMap((f) =>
      [
        ...read(`src/demo/${f}`).matchAll(/["'`]([^"'`]*demo_expire_does_not_slide[^"'`]*)["'`]/g),
      ].map((m) => m[1]!),
    );
    expect(hits.length).toBeGreaterThanOrEqual(1);
    for (const h of hits) expect(h, h).toMatch(/demo_expire_does_not_slide:\s+\S/);
  });

  it("ac494 the ideas tests use the exported query key, with no ASSUMED query key comment", () => {
    for (const f of ["ideasStates.acceptance.test.tsx", "IdeasPage.test.tsx"]) {
      const src = read(`src/features/ideas/${f}`);
      expect(src, f).not.toMatch(/ASSUMED query key/);
      expect(src, f).not.toMatch(/queryKey:\s*\["ideas"\]|setQueryData\(\["ideas"\]/);
    }
  });

  it("ac494 ui.css: one variable sizes the pinned demo block for scroll-padding-bottom and .ui-backdrop", () => {
    const css = read("src/shared/ui/ui.css");
    const scroll = /scroll-padding-bottom:\s*var\((--[\w-]+)\)/.exec(css)?.[1];
    const backdrop =
      /\.demo-foot\)?\s*\.ui-backdrop\s*\{[^}]*padding-bottom:\s*var\((--[\w-]+)\)/.exec(css)?.[1];
    expect(scroll, "scroll-padding-bottom uses a variable").toBeDefined();
    expect(backdrop, ".ui-backdrop uses a variable").toBeDefined();
    expect(scroll).toBe(backdrop);
    expect(css).toMatch(new RegExp(`${scroll}\\s*:\\s*[^;]+;`));
  });

  it("ac491 the F13 record notes the tighter socket filter and the owner's HMR check at BZ-590", () => {
    const rec = read("../docs/features/F13-ui.md");
    expect(rec).toMatch(/BZ-590/);
    expect(rec).toMatch(/HMR/);
    expect(rec).toMatch(/socket/i);
  });
});
