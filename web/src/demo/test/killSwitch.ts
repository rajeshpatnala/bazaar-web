/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// The kill switch requests, shared by the slice 45b tests and the slice 45e guard proof.
import { expect } from "vitest";
import { PHRASE } from "./demo";

export { loadDemo } from "./demo";

// `engage_count` is opaque (AC-434), so any text matches here; `demo_release_checks_count` tests its value.
const count = expect.any(String) as unknown as string;
export const OFF = {
  engaged: false,
  readable: true,
  latched: false,
  reason: null,
  engage_count: count,
};
export const on = (reason: string) => ({
  engaged: true,
  readable: true,
  latched: true,
  reason,
  engage_count: count,
});

export async function send(method: "GET" | "POST", path: string, raw?: string) {
  const res = await fetch(new URL(`/api/v1/killswitch${path}`, location.origin), {
    method,
    ...(raw === undefined ? {} : { body: raw, headers: { "Content-Type": "application/json" } }),
  });
  const text = await res.text();
  return {
    status: res.status,
    type: res.headers.get("content-type") ?? "",
    text,
    body: JSON.parse(text) as any,
  };
}
export const state = async () => (await send("GET", "")).body;
export const engage = (reason: string) => send("POST", "/engage", JSON.stringify({ reason }));
/** The body the UI sends: the phrase and the `engage_count` of the latest read, unless one is given. */
export const release = async (phrase: string, engage_count?: string) =>
  send(
    "POST",
    "/release",
    JSON.stringify({ phrase, engage_count: engage_count ?? (await state()).engage_count }),
  );

export type Reply = Awaited<ReturnType<typeof send>>;
export function expectProblem(r: Reply, status: number, code: string, label = "") {
  expect(r.status, label).toBe(status);
  expect(r.type, label).toContain("application/problem+json");
  expect(r.body, label).toMatchObject({ status, code });
}

/** AC-458's keep-state rule, as a function so it can be shown failing against a switch that forgets. */
export async function expectKeepsState() {
  expect(await state()).toEqual(OFF);
  const engaged = await engage("demo drill");
  expect(engaged.status).toBe(200);
  expect(engaged.body).toEqual(on("demo drill"));
  expect(await state()).toEqual(on("demo drill"));
  expect(await state()).toEqual(on("demo drill"));
  const released = await release(PHRASE);
  expect(released.status).toBe(200);
  expect(released.body).toEqual(OFF);
  expect(await state()).toEqual(OFF);
}
