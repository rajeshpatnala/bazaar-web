/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// The kill switch requests, shared by the slice 45b tests and the slice 45e guard proof.
import { expect } from "vitest";
import { PHRASE } from "./demo";

export { loadDemo } from "./demo";

// engage_count is a placeholder until slice 43b (AC-434) makes the demo count real.
export const OFF = {
  engaged: false,
  readable: true,
  latched: false,
  reason: null,
  engage_count: "demo.0",
};
export const on = (reason: string) => ({
  engaged: true,
  readable: true,
  latched: true,
  reason,
  engage_count: "demo.0",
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
export const release = (phrase: string) => send("POST", "/release", JSON.stringify({ phrase }));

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
