// Slice 45b: the demo kill switch (AC-463). The acceptance tests cover its contract.
import { readFileSync } from "node:fs";
import { beforeEach, expect, it } from "vitest";
import { server } from "../mocks/server";
import { demoHandlers } from "./handlers";

beforeEach(() => server.resetHandlers(...demoHandlers));

it("the demo release phrase is the one shipped in config/risk.toml", async () => {
  const phrase = /^kill_switch_release_phrase = "(.+)"/m.exec(readFileSync("../config/risk.toml", "utf8"))?.[1];
  const post = async (path: string, body: object) => {
    const res = await fetch(new URL(`/api/v1/killswitch/${path}`, location.origin), {
      method: "POST",
      body: JSON.stringify(body),
    });
    return [res.status, await res.json()];
  };
  expect((await post("engage", { reason: "check" }))[1]).toMatchObject({ engaged: true });
  expect(await post("release", { phrase })).toMatchObject([200, { engaged: false }]);
});
