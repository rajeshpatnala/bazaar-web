/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// The demo bodies and checkers shared by the slice 45d tests and the slice 45e tests and guard proofs.
import { call, get, type Json, PHRASE } from "./demo";

/** Every demo body, keyed by the request that gave it. */
export async function allBodies(): Promise<Record<string, any>> {
  const out: Record<string, any> = {};
  for (const path of [
    "auth/me",
    "status",
    "overview",
    "ideas",
    "approvals",
    "killswitch",
    "alarms",
  ]) {
    out[`GET ${path}`] = await get(`/api/v1/${path}`);
  }
  for (const idea of out["GET ideas"].ideas as Json[]) {
    out[`POST preview ${idea.id}`] = (
      await call("POST", `/api/v1/ideas/${idea.id}/paper-preview`)
    ).body;
  }
  out["POST approve"] = (await call("POST", "/api/v1/approvals/appr-1/approve")).body;
  out["POST engage"] = (await call("POST", "/api/v1/killswitch/engage", { reason: "" })).body;
  out["GET killswitch engaged"] = await get("/api/v1/killswitch");
  out["POST release"] = (await call("POST", "/api/v1/killswitch/release", { phrase: PHRASE })).body;
  return out;
}

export const present = (v: unknown) => v !== undefined && v !== null;
export const isText = (v: unknown): v is string => typeof v === "string" && v.trim() !== "";

/** A paper preview must carry its own idea's values; charges and total are only required to be money. */
export function previewProblems(idea: Json, preview: Json): string[] {
  const order: Json = preview.order ?? {};
  const out = ["symbol", "side", "entry", "stop", "quantity", "max_loss"]
    .filter((k) => !present(idea[k]) || order[k] !== idea[k])
    .map((k) => `${idea.id}: order.${k} is ${order[k]}, the idea has ${idea[k]}`);
  if (preview.low_evidence !== idea.low_evidence) out.push(`${idea.id}: low_evidence differs`);
  for (const k of ["charges", "total"]) {
    if (!(typeof order[k] === "string" && /^\d+\.\d{2}$/.test(order[k])))
      out.push(`${idea.id}: order.${k} is not a money string: ${order[k]}`);
  }
  return out;
}

export const CLAIMS: [string, RegExp][] = [
  ["certainty: guaranteed", /guarant/i],
  ["certainty: sure", /\bsure(ly)?\b/i],
  ["certainty: risk-free", /\brisk[\s-]*free\b/i],
  [
    "paper results",
    /\bpaper\b[\w\s-]{0,20}\b(results?|returns?|performance|profits?|record|history)\b/i,
  ],
  ["backtest", /back[\s-]?test/i],
  ["advice", /\b(advice|advise[sd]?|advising|advisory|advisor)\b/i],
];
export function texts(v: unknown): string[] {
  if (typeof v === "string") return [v];
  return typeof v === "object" && v !== null ? Object.values(v).flatMap(texts) : [];
}
export const claimProblems = (v: unknown) =>
  texts(v).flatMap((t) => CLAIMS.filter(([, re]) => re.test(t)).map(([name]) => `${name}: ${t}`));
