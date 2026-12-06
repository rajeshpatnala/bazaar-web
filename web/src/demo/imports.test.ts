// Production code reaches the shell and the banner by static imports; neither may pull in msw or the mocks.
import { existsSync, readFileSync, statSync } from "node:fs";
import { posix } from "node:path";
import { expect, it } from "vitest";

const STATIC = /^\s*(?:import|export)\s+(?!type\b)(?:[^;'"]*?\sfrom\s+)?["']([^"']+)["']/gm;
const isFile = (f: string) => existsSync(`src/${f}`) && statSync(`src/${f}`).isFile();

/** Every file and package reached from `entry` without a dynamic or type-only import. */
function reach(entry: string, seen = new Set<string>()) {
  seen.add(entry);
  if (!/\.tsx?$/.test(entry)) return seen;
  for (const [, spec] of readFileSync(`src/${entry}`, "utf8").matchAll(STATIC)) {
    if (!spec!.startsWith(".")) {
      seen.add(spec!);
      continue;
    }
    const base = posix.join(posix.dirname(entry), spec!);
    const file = ["", ".ts", ".tsx", "/index.ts", "/index.tsx"].map((e) => base + e).find(isFile);
    if (!file) throw new Error(`cannot resolve ${spec} from ${entry}`);
    if (!seen.has(file)) reach(file, seen);
  }
  return seen;
}
const banned = (seen: Set<string>) => [...seen].filter((f) => /^(msw(\/|$)|mocks\/)/.test(f));

it("shell_static_imports_reach_no_msw", () => {
  const seen = reach("main.tsx");
  expect([...seen]).toContain("demo/DemoBanner.tsx");
  expect(banned(seen)).toEqual([]);
});

it("demo_banner_static_imports_have_no_msw", () => {
  const seen = reach("demo/DemoBanner.tsx");
  expect(seen.size).toBeGreaterThan(1); // the walk followed its imports
  expect(banned(seen)).toEqual([]);
});
