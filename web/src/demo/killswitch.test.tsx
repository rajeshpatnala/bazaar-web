// Slice 45b: the demo kill switch follows the real route's contract, in memory only (AC-458, 463).
import { readFileSync } from "node:fs";
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setCsrfToken } from "../api/client";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { escapeControl } from "./data/safety";
import { demoHandlers } from "./handlers";

const PHRASE = "RELEASE KILL SWITCH";

const call = async (path: "" | "/engage" | "/release", body?: string) => {
  const res = await fetch(new URL(`/api/v1/killswitch${path}`, location.origin), {
    ...(body === undefined ? {} : { method: "POST", body, headers: { "Content-Type": "application/json" } }),
  });
  return { status: res.status, type: res.headers.get("content-type"), body: await res.json() };
};
const read = async () => (await call("")).body;
const engage = (reason: string) => call("/engage", JSON.stringify({ reason }));
const release = (phrase: string) => call("/release", JSON.stringify({ phrase }));

const OFF = { engaged: false, latched: false, readable: true, reason: null };
const on = (reason: string) => ({ engaged: true, latched: true, readable: true, reason });

beforeEach(() => server.resetHandlers(...demoHandlers));
afterEach(async () => {
  await release(PHRASE);
  setCsrfToken(null);
});

it("demo_kill_switch_keeps_state", async () => {
  expect(await read()).toEqual(OFF);
  expect((await engage("prices look wrong")).body).toEqual(on("prices look wrong"));
  expect(await read()).toEqual(on("prices look wrong"));
  expect((await release(PHRASE)).body).toEqual(OFF);
  expect(await read()).toEqual(OFF);
});

it("demo_kill_switch_edges: blank, twice, released twice and the byte cap", async () => {
  await engage(" \t\n ");
  expect(await read()).toEqual(on("unspecified"));
  const second = await engage("newer reason");
  expect([second.status, second.body]).toEqual([200, on("unspecified")]);
  expect(await read()).toEqual(on("unspecified"));
  await release(PHRASE);
  await engage("  first reason  ");
  await engage("newer reason");
  expect(await read()).toEqual(on("first reason"));

  // 500 bytes pass; the cap counts bytes, not characters, and holds in both states.
  for (const state of [on("first reason"), OFF]) {
    if (!state.engaged) await release(PHRASE);
    for (const long of ["x".repeat(501), "é".repeat(251)]) {
      const r = await engage(long);
      expect(r.status).toBe(422);
      expect(r.type).toBe("application/problem+json");
      expect(r.body).toMatchObject({ code: "validation_error", errors: [{ field: "text" }] });
      expect(await read()).toEqual(state);
    }
  }
  expect((await engage("é".repeat(250))).body).toEqual(on("é".repeat(250)));

  await release(PHRASE);
  const again = await release(PHRASE);
  expect([again.status, again.body]).toEqual([200, OFF]);
});

it.each(["", "release kill switch", `${PHRASE} `, "wrong phrase"])(
  "demo_kill_switch_edges: release with %j is refused and stays engaged",
  async (phrase) => {
    await engage("keep");
    const r = await release(phrase);
    expect(r.status).toBe(403);
    expect(r.body.code).toBe("release_phrase_mismatch");
    if (phrase.trim()) expect(r.body.detail).not.toContain(phrase.trim());
    expect(await read()).toEqual(on("keep"));
  },
);

it("demo_kill_switch_edges: an over-long phrase is a 422 and the switch stays engaged", async () => {
  await engage("keep");
  const r = await release("p".repeat(501));
  expect([r.status, r.body.code, r.body.errors[0].field]).toEqual([422, "validation_error", "text"]);
  expect(await read()).toEqual(on("keep"));
});

it("the demo release phrase is the one shipped in config/risk.toml", () => {
  expect(readFileSync("../config/risk.toml", "utf8")).toContain(`kill_switch_release_phrase = "${PHRASE}"`);
});

const BAD_SYNTAX = ["", "{", "not json", '{"reason":"x",}', '{"reason":"\\ud800"}', '{"phrase":"\\ud800"}'];
const WRONG_SHAPE = [
  ...["null", "[]", '"x"', "{}", '{"a":"b"}', '{"reason":1}', '{"phrase":1}', '{"reason":null}'],
  '{"reason":"x","actor":"me"}',
  `{"phrase":"${PHRASE}","x":1}`,
];
const refusals: [string, number, string][] = [
  ...BAD_SYNTAX.map((b): [string, number, string] => [b, 400, "bad_request"]),
  ...WRONG_SHAPE.map((b): [string, number, string] => [b, 422, "validation_error"]),
];
// A lone surrogate is only a syntax matter on the route whose field carries it.
const routesFor = (body: string) =>
  body.includes("ud800")
    ? [body.includes("reason") ? ("/engage" as const) : ("/release" as const)]
    : (["/engage", "/release"] as const);

it.each(refusals)("demo_kill_switch_edges: body %j is refused with %i %s", async (body, status, code) => {
  for (const state of [OFF, on("keep")]) {
    if (state.engaged) await engage("keep");
    for (const path of routesFor(body)) {
      const r = await call(path, body);
      expect([r.status, r.body.code], path).toEqual([status, code]);
      expect(await read(), path).toEqual(state);
    }
  }
});

// The first five are the cases of `escape_control`'s tests in crates/server/src/dto/mod.rs.
it.each([
  ["\x1b[31mx\x07", "\\x1b[31mx\\x07"],
  ["a\nb\r\0", "a\\x0ab\\x0d\\x00"],
  ["\u{85}\u{2028}x", "\\x85\\u{2028}x"],
  ["a\u{202e}b\u{2066}\u{200b}\u{feff}\u{2029}", "a\\u{202e}b\\u{2066}\\u{200b}\\u{feff}\\u{2029}"],
  ["हिन्दी plain ₹ text \\ kept", "हिन्दी plain ₹ text \\ kept"],
  ["\x7f\u{ad}\u{600}\u{61c}\u{180e}\u{fff9}\u{1d173}\u{e0001}\u{e007f}", "\\x7f\\xad\\u{600}\\u{61c}\\u{180e}\\u{fff9}\\u{1d173}\\u{e0001}\\u{e007f}"],
])("demo_kill_reason_escaped: %j", async (raw, shown) => {
  expect(escapeControl(raw)).toBe(shown);
  await engage(`z${raw}z`);
  expect((await read()).reason).toBe(`z${shown}z`);
});

it("demo_kill_reason_escaped: trimmed as the server trims, then escaped", async () => {
  await engage("\u{85}\u{3000}why\u{feff}");
  expect((await read()).reason).toBe("why\\u{feff}");
});

it("demo_kill_state_memory_only", async () => {
  const stored = vi.spyOn(Storage.prototype, "setItem");
  await engage("memory only");
  expect(stored).not.toHaveBeenCalled();
  expect(document.cookie).toBe("");
  stored.mockRestore();
  expect(readFileSync("src/demo/data/safety.ts", "utf8")).not.toMatch(
    /localStorage|sessionStorage|indexedDB|\.cookie/i,
  );
  // A reload is a fresh module: it starts released.
  vi.resetModules();
  const fresh = await import("./data/safety");
  expect(fresh.demoKillSwitch()).toEqual(OFF);
});

it("demo_kill_switch_keeps_state: through the panel, with a refused release first", async () => {
  renderApp({ route: "/" });
  const panel = await screen.findByRole("region", { name: "Kill switch" });
  await within(panel).findByText("OFF");
  await userEvent.click(within(panel).getByRole("button", { name: "Engage kill switch" }));
  await userEvent.click(await screen.findByRole("button", { name: "Engage now" }));
  await within(panel).findByText("ENGAGED");

  const releaseWith = async (phrase: string) => {
    await userEvent.click(within(panel).getByRole("button", { name: "Release..." }));
    await userEvent.type(screen.getByLabelText("Release phrase"), phrase);
    await userEvent.click(screen.getByRole("button", { name: "Confirm release" }));
  };
  await releaseWith("not the phrase");
  await within(panel).findByText(/Release failed\. The typed release phrase does not match/);
  await within(panel).findByText("ENGAGED");

  await releaseWith(PHRASE);
  await within(panel).findByText("OFF");
});
