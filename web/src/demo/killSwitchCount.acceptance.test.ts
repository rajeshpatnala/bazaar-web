// LIVE slice 43b, AC-434: the demo release returns `engage_count` on reads and checks it on release, with the same
// codes as the real route (AC-433).
import { beforeEach, describe, expect, it } from "vitest";
import { PHRASE } from "./test/demo";
import { engage, expectProblem, loadDemo, release, send, state } from "./test/killSwitch";

const post = (body: object) => send("POST", "/release", JSON.stringify(body));
const count = async (): Promise<string> => (await state()).engage_count;

describe("AC-434: demo release checks the engage count", () => {
  beforeEach(loadDemo);

  it("ac434 demo_release_checks_count: every engage changes the value, a read does not", async () => {
    const start = await count();
    expect(typeof start).toBe("string");
    expect(start).not.toBe("");
    expect(await count()).toBe(start);
    await engage("first");
    const one = await count();
    await engage("again"); // the first reason is kept, but the value moves
    const two = await count();
    expect(new Set([start, one, two]).size).toBe(3);
    expect(await count()).toBe(two);
  });

  it("ac434 demo_release_checks_count: missing or wrong type is 422 naming engage_count", async () => {
    await engage("drill");
    const before = await state();
    const bodies: object[] = [
      { phrase: PHRASE },
      ...[null, 1, true, [before.engage_count], { value: before.engage_count }].map(
        (engage_count) => ({
          phrase: PHRASE,
          engage_count,
        }),
      ),
    ];
    for (const body of bodies) {
      const label = JSON.stringify(body);
      const r = await post(body);
      expectProblem(r, 422, "validation_error", label);
      expect(r.body.errors, label).toContainEqual(
        expect.objectContaining({ field: "engage_count" }),
      );
      expect(await state(), label).toEqual(before);
    }
  });

  it("ac434 demo_release_checks_count: a stale value is 409 kill_switch_changed and stays engaged", async () => {
    await engage("a");
    const old = await count();
    await engage("b");
    const before = await state();
    for (const stale of [old, "", "garbage-count-value", `${before.engage_count} `]) {
      const r = await release(PHRASE, stale);
      expectProblem(r, 409, "kill_switch_changed", JSON.stringify(stale));
      if (stale === "garbage-count-value") expect(r.text).not.toContain(stale);
      expect(await state()).toEqual(before);
    }
    const r = await release(PHRASE, before.engage_count);
    expect(r.status).toBe(200);
    expect(r.body.engaged).toBe(false);
    expect((await state()).engaged).toBe(false);
  });

  it("ac434 demo_release_checks_count: a value from before a page reload is stale", async () => {
    await engage("a");
    const old = await count();
    await loadDemo();
    await engage("a"); // the same number of engages as before the reload
    expectProblem(await release(PHRASE, old), 409, "kill_switch_changed");
    expect((await state()).engaged).toBe(true);
  });

  it("ac434 demo_release_checks_count: the order of the two keys does not matter", async () => {
    await engage("a");
    expect((await post({ engage_count: await count(), phrase: PHRASE })).status).toBe(200);
  });

  it("ac434 demo_release_checks_count: the phrase is checked before the count", async () => {
    await engage("a");
    const old = await count();
    await engage("b");
    const before = await state();
    for (const sent of [old, before.engage_count]) {
      expectProblem(await release("WRONG PHRASE", sent), 403, "release_phrase_mismatch");
      expect(await state()).toEqual(before);
    }
  });

  it("ac434 demo_release_checks_count: an unknown field or an over-long value releases nothing", async () => {
    await engage("a");
    const before = await state();
    const extra = await post({ phrase: PHRASE, engage_count: before.engage_count, force: true });
    expectProblem(extra, 422, "validation_error", "unknown field");
    expectProblem(await release(PHRASE, "9".repeat(501)), 422, "validation_error", "501 bytes");
    expect(await state()).toEqual(before);
  });
});
