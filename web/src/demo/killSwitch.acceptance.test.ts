// Acceptance tests for BZ-LIVE slice 45b: the demo kill switch (AC-458, 463). It follows the real route
// (`crates/server/src/routes/killswitch.rs`) and keeps its state in module memory only.
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { safetyHandlers } from "../mocks/safety";
import { server } from "../mocks/server";
import { PHRASE } from "./test/demo";
import {
  engage,
  expectKeepsState,
  expectProblem,
  loadDemo,
  OFF,
  on,
  release,
  send,
  state,
} from "./test/killSwitch";

beforeEach(loadDemo);
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("slice 45b demo kill switch", () => {
  it("ac458 demo_kill_switch_keeps_state", async () => {
    await expectKeepsState();
  });

  it("ac464 guard proof: the stateless mock, a switch that forgets, fails the keep-state check", async () => {
    server.resetHandlers(...safetyHandlers);
    await expect(expectKeepsState()).rejects.toThrow();
  });

  it.each(["", "   ", "\t \n"])(
    "ac463 demo_kill_switch_edges: blank reason %j stores unspecified",
    async (blank) => {
      expect((await engage(blank)).body).toEqual(on("unspecified"));
      expect(await state()).toEqual(on("unspecified"));
    },
  );

  it.each([
    ["500 ASCII bytes", "a".repeat(500)],
    ["500 bytes of two-byte letters", "\u00e9".repeat(250)],
  ])("ac463 demo_kill_switch_edges: %s is accepted", async (_n, reason) => {
    expect((await engage(reason)).body).toEqual(on(reason));
  });

  it.each([
    ["501 ASCII bytes", "a".repeat(501)],
    ["502 bytes in 251 characters", "\u00e9".repeat(251)],
    ["504 bytes in 126 astral characters", "\u{1F600}".repeat(126)],
    ["501 blanks", " ".repeat(501)],
  ])(
    "ac463 demo_kill_switch_edges: %s is a 422 on `text` and changes nothing",
    async (_n, reason) => {
      for (const before of [OFF, on("first")]) {
        if (before.engaged) await engage("first");
        const r = await engage(reason);
        expectProblem(r, 422, "validation_error", `while ${before.engaged ? "engaged" : "off"}`);
        expect(r.body.errors).toEqual([expect.objectContaining({ field: "text" })]);
        expect(await state()).toEqual(before);
      }
    },
  );

  it("ac463 demo_kill_switch_edges: engage while engaged writes nothing and keeps the first reason", async () => {
    await engage("first");
    const again = await engage("second");
    expect(again.status).toBe(200);
    expect(again.body).toEqual(on("first"));
    expect(await state()).toEqual(on("first"));
  });

  it.each([
    ["empty", ""],
    ["lower case", PHRASE.toLowerCase()],
    ["trailing space", `${PHRASE} `],
    ["leading space", ` ${PHRASE}`],
    ["short", "RELEASE"],
    ["another phrase", "please let me trade"],
  ])(
    "ac463 demo_kill_switch_edges: a wrong phrase (%s) is refused and stays engaged",
    async (name, phrase) => {
      await engage("manual");
      const r = await release(phrase);
      expectProblem(r, 403, "release_phrase_mismatch");
      if (name === "another phrase") expect(r.text).not.toContain(phrase); // never echoed
      expect(await state()).toEqual(on("manual"));
    },
  );

  it("ac463 demo_kill_switch_edges: an over-long phrase is a 422 on `text`, is not echoed and stays engaged", async () => {
    await engage("manual");
    const long = "z".repeat(501);
    const r = await release(long);
    expectProblem(r, 422, "validation_error");
    expect(r.body.errors).toEqual([expect.objectContaining({ field: "text" })]);
    expect(r.text).not.toContain(long);
    expect(await state()).toEqual(on("manual"));
  });

  it("ac463 demo_kill_switch_edges: release while released stays released", async () => {
    for (const attempt of [1, 2]) {
      const r = await release(PHRASE);
      expect(r.status, `attempt ${attempt}`).toBe(200);
      expect(r.body).toEqual(OFF);
    }
    expectProblem(await release("wrong phrase"), 403, "release_phrase_mismatch");
    expect(await state()).toEqual(OFF);
  });

  describe.each(["/engage", "/release"])("malformed body on %s", (path) => {
    it.each(["", "{", "not json", '{"reason": "x"'])(
      "ac463 demo_kill_switch_edges: %j is a 400 and changes nothing",
      async (raw) => {
        expectProblem(await send("POST", path, raw), 400, "bad_request", `off ${raw}`);
        expect(await state()).toEqual(OFF);
        await engage("manual");
        expectProblem(await send("POST", path, raw), 400, "bad_request", `engaged ${raw}`);
        expect(await state()).toEqual(on("manual"));
      },
    );

    it.each([
      "null",
      "[]",
      '"x"',
      "{}",
      '{"reason": 5, "phrase": 5}',
      '{"reason": null, "phrase": null}',
    ])("ac463 demo_kill_switch_edges: wrong shape %s is a 422 and changes nothing", async (raw) => {
      for (const before of [OFF, on("manual")]) {
        if (before.engaged) await engage("manual");
        const r = await send("POST", path, raw);
        expectProblem(r, 422, "validation_error", raw);
        expect(await state()).toEqual(before);
      }
    });
  });

  // The cases of `escape_control`'s Rust tests, wrapped in `<>` so that trimming cannot hide a character.
  it.each([
    ["\x1b[31mx\x07", "\\x1b[31mx\\x07"],
    ["a\nb\r\0", "a\\x0ab\\x0d\\x00"],
    ["\u0085\u2028x", "\\x85\\u{2028}x"],
    ["a\u202eb\u2066\u200b\ufeff\u2029", "a\\u{202e}b\\u{2066}\\u{200b}\\u{feff}\\u{2029}"],
    ["\u0939\u093f\u0928\u094d\u0926\u0940", "\u0939\u093f\u0928\u094d\u0926\u0940"],
    ["plain \u20b9 text", "plain \u20b9 text"],
    ["back\\slash \u{1F600}", "back\\slash \u{1F600}"],
    ["\t\x7f\x9f\xad", "\\x09\\x7f\\x9f\\xad"],
    [
      "\u{e0001}\u{e0020}\u{e007f}\u{1d173}\u{1d17a}",
      "\\u{e0001}\\u{e0020}\\u{e007f}\\u{1d173}\\u{1d17a}",
    ],
  ])("ac463 demo_kill_reason_escaped: %j", async (raw, escaped) => {
    const reply = await engage(`<${raw}>`);
    expect(reply.body.reason).toBe(`<${escaped}>`);
    expect((await state()).reason).toBe(`<${escaped}>`);
    expect((await state()).reason).toBe(`<${escaped}>`); // not escaped a second time
  });

  it("ac463 demo_kill_reason_escaped: every edge of the format ranges of `is_format_or_separator`", async () => {
    const ranges: [number, number][] = [
      [0x600, 0x605],
      [0x61c, 0x61c],
      [0x6dd, 0x6dd],
      [0x70f, 0x70f],
      [0x180e, 0x180e],
      [0x200b, 0x200f],
      [0x2028, 0x202e],
      [0x2060, 0x206f],
      [0xfeff, 0xfeff],
      [0xfff9, 0xfffb],
    ];
    const inside = (n: number) => ranges.some(([a, b]) => n >= a && n <= b);
    for (const n of new Set(ranges.flatMap(([a, b]) => [a - 1, a, b, b + 1]))) {
      await loadDemo(); // each from a fresh switch, whatever the re-engage rule is
      const c = String.fromCodePoint(n);
      const want = inside(n) ? `\\u{${n.toString(16)}}` : c;
      expect((await engage(`<${c}>`)).body.reason, `U+${n.toString(16)}`).toBe(`<${want}>`);
    }
  });

  // Reads are not spied: MSW's own cookie store reads localStorage. The source check below covers them.
  it("ac463 demo_kill_state_memory_only: nothing is written to browser storage or a cookie", async () => {
    const writes = vi.spyOn(Storage.prototype, "setItem");
    const cookie = vi.spyOn(Document.prototype, "cookie", "set");
    const idb = vi.fn();
    vi.stubGlobal("indexedDB", { open: idb, deleteDatabase: idb });
    await expectKeepsState();
    await engage("manual");
    expect(writes).not.toHaveBeenCalled();
    expect(cookie).not.toHaveBeenCalled();
    expect(idb).not.toHaveBeenCalled();
  });

  it("ac463 demo_kill_state_memory_only: a reload starts released", async () => {
    await engage("before reload");
    expect(await state()).toEqual(on("before reload"));
    await loadDemo();
    expect(await state()).toEqual(OFF);
  });

  it("ac463 demo_kill_state_memory_only: no demo source names a browser store", () => {
    const files = readdirSync("src/demo", { recursive: true, encoding: "utf8" }).filter(
      (f) => /\.tsx?$/.test(f) && !/\.test\./.test(f),
    );
    for (const f of files) {
      expect(readFileSync(`src/demo/${f}`, "utf8"), f).not.toMatch(
        /localStorage|sessionStorage|indexedDB|document\.cookie|cookieStore|caches\.open/,
      );
    }
  });
});
