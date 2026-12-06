/* eslint-disable @typescript-eslint/no-explicit-any -- bodies are read as sent, so their shape is under test */
// The demo bodies and checkers shared by the slice 45d tests and the slice 45e tests and guard proofs.
// Developer changes to the tester's version (e27785c): `riskConfig` also reads unquoted numbers (looser, TS-236-1);
// `approvalTtlMs` and `minBuffer` are new; `limitProblems` counts max loss + max(charges, minBuffer), never less
// than before. No assertion was removed and no limit raised.
import { readFileSync } from "node:fs";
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

/** One number of `config/risk.toml`, read from the shipped file; a missing key throws. */
function riskConfig(section: string, key: string): number {
  const toml = readFileSync("../config/risk.toml", "utf8");
  const body = toml.split(/^\[/m).find((s) => s.startsWith(`${section}]`)) ?? "";
  const found = new RegExp(`^${key}\\s*=\\s*"?([0-9.]+)"?`, "m").exec(body)?.[1];
  if (found === undefined) throw new Error(`config/risk.toml has no [${section}] ${key}`);
  return Number(found);
}

/** The approval window of `config/risk.toml`, in milliseconds. */
export const approvalTtlMs = () => riskConfig("execution", "approval_ttl_secs") * 1000;

/** The limits an allowed demo idea has to fit, in paise, read from the shipped config, never written here (AC-466). */
export function riskLimits(): { maxRisk: number; maxNotional: number; minBuffer: number } {
  const cash = riskConfig("execution", "paper_starting_cash_inr");
  // Cash in rupees times a percentage is that many paise.
  return {
    maxRisk: cash * riskConfig("limits", "max_risk_per_trade_pct"),
    maxNotional: Math.min(
      cash * riskConfig("limits", "max_position_value_pct"),
      riskConfig("limits", "max_notional_per_order_inr") * 100,
    ),
    minBuffer: riskConfig("limits", "min_charges_slippage_buffer") * 100,
  };
}

const paise = (v: unknown) =>
  typeof v === "string" && /^\d+\.\d{2}$/.test(v) ? Number(v.replace(".", "")) : Number.NaN;

/**
 * For a preview that says `allow`: the idea's figures and the preview's own figures must both fit the limits.
 * A figure that cannot be read is a problem, never a pass.
 */
export function limitProblems(idea: Json, preview: Json, limits = riskLimits()): string[] {
  if (preview.gate?.verdict !== "allow") return [];
  const order: Json = preview.order ?? {};
  const out: string[] = [];
  const figures: [string, Json][] = [
    ["idea", idea],
    ["preview", order],
  ];
  for (const [name, f] of figures) {
    // As G02: the charges allowance is never below the configured floor.
    const risk = paise(f.max_loss) + Math.max(paise(order.charges), limits.minBuffer);
    if (!(risk <= limits.maxRisk))
      out.push(
        `${idea.id} ${name}: max loss plus charges is ${risk} paise, over ${limits.maxRisk}`,
      );
    const notional =
      Number.isInteger(f.quantity) && f.quantity > 0 ? f.quantity * paise(f.entry) : Number.NaN;
    if (!(notional <= limits.maxNotional))
      out.push(`${idea.id} ${name}: notional is ${notional} paise, over ${limits.maxNotional}`);
  }
  return out;
}

/** A refusal reason that names late data. */
export const DELAY_REASON = /delay|stale|out of date|\bold\b/i;

/** A delayed idea's preview must be a refusal that says the data is the reason. */
export function delayedProblems(idea: Json, preview: Json): string[] {
  if (idea.data_delayed !== true) return [];
  const out: string[] = [];
  if (preview.gate?.verdict !== "block")
    out.push(`${idea.id}: delayed data, but the verdict is ${preview.gate?.verdict}`);
  if (!texts(preview.gate?.reasons).some((r) => DELAY_REASON.test(r)))
    out.push(`${idea.id}: no reason says the data is delayed`);
  return out;
}
