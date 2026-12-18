import { queryOptions } from "@tanstack/react-query";
import { ApiError, apiJson } from "../../api/client";
import { formatIstIso } from "../../shared/lib/format-ist";
import type { Overview } from "./types";

/** Rupees with exactly 2 decimals. Capital carries no sign; a day's profit or loss may be negative. */
const MONEY = { capital: /^\d+\.\d{2}$/, day_pnl: /^-?\d+\.\d{2}$/ };

function validTime(v: unknown): boolean {
  try {
    return typeof v === "string" && formatIstIso(v) !== "";
  } catch {
    return false;
  }
}

function isCount(v: unknown): boolean {
  return typeof v === "number" && Number.isInteger(v) && v >= 0;
}

/** A reason is shown as one line of text: something visible, no control or bidi characters, no line breaks. */
function isReason(v: unknown): boolean {
  return (
    typeof v === "string" &&
    v.replace(/\p{Default_Ignorable_Code_Point}/gu, "").trim() !== "" &&
    !/[\p{Cc}\p{Zl}\p{Zp}\p{Bidi_Control}]/u.test(v)
  );
}

/** A figure is a known amount with no reason, or null with its own reason. Anything else is refused. */
function figureOk(value: unknown, reasons: unknown, key: keyof typeof MONEY): boolean {
  if (reasons != null && (typeof reasons !== "object" || Array.isArray(reasons))) return false;
  const reason = (reasons as Record<string, unknown> | null | undefined)?.[key];
  if (value === null) return isReason(reason);
  return typeof value === "string" && MONEY[key].test(value) && reason === undefined;
}

function parseOverview(raw: unknown): Overview {
  const o = raw as Partial<Record<keyof Overview, unknown>> | null;
  if (
    !o ||
    !validTime(o.as_of) ||
    !figureOk(o.capital, o.unknown_reasons, "capital") ||
    !figureOk(o.day_pnl, o.unknown_reasons, "day_pnl") ||
    !isCount(o.open_positions) ||
    !isCount(o.ideas_today) ||
    typeof o.regime !== "string" ||
    o.regime === "" ||
    typeof o.execution_mode !== "string" ||
    o.execution_mode === "" ||
    typeof o.data_delayed !== "boolean"
  ) {
    throw new ApiError(0, "bad_shape", "Unexpected overview from the server.");
  }
  return o as Overview;
}

// PROVISIONAL: `apiJson` until `/api/v1/overview` is in the generated schema (BZ-509).
export const overviewQuery = queryOptions({
  queryKey: ["overview"],
  queryFn: async (): Promise<Overview> => parseOverview(await apiJson("/api/v1/overview")),
});
