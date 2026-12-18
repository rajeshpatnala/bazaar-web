// Slice 45b (AC-463): the acceptance tests cover the demo kill switch; this ties its phrase to the config.
import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { demoEngage, demoKillSwitch, demoRelease } from "./samples/safety";

const releaseWith = (phrase: unknown) =>
  demoRelease(JSON.stringify({ phrase, engage_count: demoKillSwitch().engage_count }));

// Guard proof (AC-464, the 45b guards), 2026-12-04: each removed once, the named tests failed, then restored.
// approve override -> ac462 says_nothing_recorded; kill switch forgets -> ac458 keeps_state; phrase check, 500-byte
// cap, shape and syntax refusals -> ac463 edges; first reason kept -> ac463 engage while engaged; escaping ->
// ac463 reason_escaped; a write to browser storage -> ac463 state_memory_only; JS trim, no pair check -> below.

it("the demo release phrase is the one shipped in config/risk.toml", () => {
  const phrase = /^kill_switch_release_phrase = "(.+)"/m.exec(
    readFileSync("../config/risk.toml", "utf8"),
  )?.[1];
  expect(releaseWith(phrase).status).toBe(200);
});

it.each([
  ["\u0085", "unspecified"],
  ["\uFEFF", "\\u{feff}"],
  [" x\u0085", "x"],
])("ac463 the demo kill switch trims %j as the server does", (reason, stored) => {
  releaseWith("RELEASE KILL SWITCH");
  expect(demoEngage(JSON.stringify({ reason })).body).toMatchObject({ reason: stored });
});

it("ac463 a lone half of a character pair is a syntax error", () => {
  expect(demoEngage('{"reason":"\\ud800"}').status).toBe(400);
});
