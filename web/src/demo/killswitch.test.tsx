// Slice 45b (AC-463): the acceptance tests cover the demo kill switch; this ties its phrase to the config.
import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { demoRelease } from "./samples/safety";

it("the demo release phrase is the one shipped in config/risk.toml", () => {
  const phrase = /^kill_switch_release_phrase = "(.+)"/m.exec(readFileSync("../config/risk.toml", "utf8"))?.[1];
  expect(demoRelease(JSON.stringify({ phrase })).status).toBe(200);
});
