import { queryOptions } from "@tanstack/react-query";
import { ApiError } from "../../api/client";
import { formatIstIso } from "../../shared/lib/format-ist";
import type { Idea, IdeasResponse } from "./types";

const MONEY_2DP = /^-?\d+\.\d{2}$/;
/** A risk figure: unsigned, 2 decimals, never zero (a zero risk is not a size). */
const RISK_2DP = /^\d+\.\d{2}$/;
const isMoney = (v: unknown) => typeof v === "string" && MONEY_2DP.test(v);
const bad = () => new ApiError(0, "bad_shape", "Unexpected ideas response");
const text = (v: unknown): v is string => typeof v === "string" && v.trim() !== "";

function validTime(v: unknown): boolean {
  try {
    return typeof v === "string" && formatIstIso(v) !== "";
  } catch {
    return false;
  }
}

/** A blocked idea has no size at all; an open one has a whole quantity of 1 or more and a 2-decimal max loss. */
function checkIdea(raw: unknown): void {
  const i = raw as Partial<Record<keyof Idea, unknown>> | null;
  if (!i || typeof i !== "object" || !Array.isArray(i.why)) throw bad();
  if (!text(i.id) || !text(i.symbol) || (i.side !== "buy" && i.side !== "sell")) throw bad();
  if (typeof i.low_evidence !== "boolean" || typeof i.data_delayed !== "boolean") throw bad();
  if (!isMoney(i.entry) || !isMoney(i.stop) || !isMoney(i.target)) throw bad();
  const blocked = i.blocked as { rule?: unknown; reason?: unknown } | null | undefined;
  if (blocked !== null && blocked !== undefined) {
    if (typeof blocked !== "object" || !text(blocked.rule) || !text(blocked.reason)) throw bad();
    if (i.quantity !== null && i.quantity !== undefined) throw bad();
    if (i.max_loss !== null && i.max_loss !== undefined) throw bad();
    return;
  }
  if (typeof i.quantity !== "number" || !Number.isInteger(i.quantity) || i.quantity < 1)
    throw bad();
  if (typeof i.max_loss !== "string" || !RISK_2DP.test(i.max_loss) || /^0+\.00$/.test(i.max_loss))
    throw bad();
}

export function parseIdeas(body: unknown): IdeasResponse {
  const b = body as Partial<Record<keyof IdeasResponse, unknown>> | null;
  if (!b || !Array.isArray(b.ideas) || !validTime(b.as_of)) throw bad();
  const u = b.unavailable as { code?: unknown; reason?: unknown } | null | undefined;
  if (u !== null && u !== undefined) {
    if (typeof u !== "object" || !text(u.code) || !text(u.reason) || b.ideas.length > 0)
      throw bad();
  }
  b.ideas.forEach(checkIdea);
  return b as IdeasResponse;
}

// PROVISIONAL: plain fetch until `/api/v1/ideas` is in the generated schema.
export const ideasQuery = queryOptions({
  queryKey: ["ideas"],
  queryFn: async (): Promise<IdeasResponse> => {
    const r = await fetch("/api/v1/ideas", {
      credentials: "same-origin",
      signal: AbortSignal.timeout(10_000),
    });
    if (!r.ok) throw new ApiError(r.status, "ideas", `Request failed (${r.status})`);
    return parseIdeas(await r.json());
  },
});
