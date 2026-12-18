// Acceptance tests for BZ-LIVE slice 49 (AC-493): the demo checkers live once, in `./test/checkers`, each shown failing.
// ASSUMED: `moneyProblems(value)` called with one argument; `sourceProblems(file, source)` with a `demo/samples/...` path
// (as overview.test.tsx does); `MONEY_KEYS`, `COUNT_KEYS` are arrays or sets; `BANNED` is `[name, RegExp][]`.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { BANNED, COUNT_KEYS, MONEY_KEYS, moneyProblems, sourceProblems } from "./test/checkers";

const list = (x: Iterable<string>) => [...x];
const file = "demo/samples/x.ts";

describe("slice 49 one checker", () => {
  it("ac493 demo_checkers_live_once: both overview tests import them and define none", () => {
    for (const f of ["overview.test.tsx", "overview.acceptance.test.ts"]) {
      const src = readFileSync(`src/demo/${f}`, "utf8");
      expect(src, f).toMatch(/from\s+["']\.\/test\/checkers["']/);
      for (const name of ["moneyProblems", "MONEY_KEYS", "COUNT_KEYS", "BANNED", "sourceProblems"])
        expect(src, `${f} defines ${name}`).not.toMatch(
          new RegExp(`(function|const|let)\\s+${name}\\b`),
        );
    }
  });

  it("ac493 demo_checkers_live_once: the key lists hold the union of both old copies", () => {
    expect(list(MONEY_KEYS).sort()).toEqual(
      ["capital", "charges", "day_pnl", "entry", "max_loss", "stop", "target", "total"].sort(),
    );
    expect(list(COUNT_KEYS)).toEqual(
      expect.arrayContaining([
        "quantity",
        "qty",
        "open_positions",
        "ideas_today",
        "version",
        "status",
      ]),
    );
  });

  it.each<[object, string]>([
    [{ capital: 100000 }, "a number for money"],
    [{ day_pnl: "-420" }, "money without 2 decimals"],
    [{ rows: [{ margin: 12.5 }] }, "an unknown number"],
    [{ rows: [{ cash_left: "12.5" }] }, "numeric text without 2 decimals"],
  ])("ac493 demo_money_checker_shown_failing: refuses %j (%s)", (bad: object) => {
    expect(moneyProblems(bad).length).toBeGreaterThan(0);
  });

  it("ac493 demo_money_checker_shown_failing: accepts good money and known counts", () => {
    expect(
      moneyProblems({
        capital: "100000.00",
        quantity: 3,
        status: 404,
        rows: [{ max_loss: "480.00" }],
      }),
    ).toEqual([]);
  });

  it("ac493 demo_banned_is_the_union: names every banned construct of both old lists", () => {
    const names = BANNED.map(([n]) => n);
    for (const n of [
      "fetch",
      "XMLHttpRequest",
      "WebSocket",
      "sendBeacon",
      "EventSource",
      "import.meta.glob",
    ])
      expect(names, n).toContain(n);
    expect(names.some((n) => /data/i.test(n))).toBe(true);
    expect(names.some((n) => /url/i.test(n))).toBe(true);
    expect(names.some((n) => /import/i.test(n))).toBe(true);
  });

  it.each([
    ["fetch", 'export const x = fetch("/a");'],
    ["XMLHttpRequest", "new XMLHttpRequest();"],
    ["WebSocket", "new WebSocket(u);"],
    ["sendBeacon", "navigator.sendBeacon(u);"],
    ["EventSource", "new EventSource(u);"],
    ["import.meta.glob", "import.meta.glob('./*.json');"],
    ["data folder", 'const p = "data/ticks.csv";'],
    ["absolute http URL", 'const u = "http://example.com";'],
    ["absolute ws URL", 'const u = "ws://example.com";'],
    ["computed import", "const m = await import(name);"],
    ["outside import", 'import x from "lodash";'],
    ["value import of an API type file", 'import { a } from "../../api/schema";'],
  ])("ac493 demo_source_checker_shown_failing: refuses %s", (_n, bad) => {
    expect(sourceProblems(file, bad), bad).not.toEqual([]);
  });

  it("ac493 demo_source_checker_shown_failing: accepts a type-only API import and a demo import", () => {
    const fine =
      'import type { components } from "../../api/schema";\nimport { a } from "../handlers";\nexport const x = 1;';
    expect(sourceProblems(file, fine)).toEqual([]);
  });
});
