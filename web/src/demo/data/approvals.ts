import type { components } from "../../api/schema";
import type { ApprovalResult, PaperPreview } from "../../features/orders/types";
import { demoIdeas } from "./ideas";
import { istAt } from "./time";

type S = components["schemas"];

const TTL_MS = 300_000;
let firstRead: number | undefined;

/** Stamped at the first read and then kept, so the list stays the same and its entries really run out. */
export function demoApprovals(): S["ApprovalListDto"] {
  const base = (firstRead ??= Date.now());
  const row = (id: string, symbol: string, qty: number, ageMs: number): S["ApprovalDto"] => ({
    id,
    symbol,
    side: "buy",
    qty,
    created_at: istAt(-ageMs, base),
    expires_at: istAt(TTL_MS - ageMs, base),
  });
  return {
    approvals: [
      row("000000000000000000000000000000a2", "MARUTI", 1, 240_000), // close to expiry: 1 minute left
      row("000000000000000000000000000000a1", "RELIANCE", 8, 30_000),
    ],
  };
}

/** Estimated charges and order value per idea. */
const COSTS: Record<string, { charges: string; total: string }> = {
  "idea-1": { charges: "28.40", total: "22800.00" }, // invented for demo
  "idea-2": { charges: "25.10", total: "19680.00" }, // invented for demo
  "idea-3": { charges: "27.30", total: "21780.00" }, // invented for demo
  "idea-4": { charges: "17.20", total: "12400.00" }, // invented for demo
};

/** The review dialog's figures for one demo idea. Stale data does not pass; an unknown id has no preview. */
export function demoPreview(ideaId: string): PaperPreview | undefined {
  const idea = demoIdeas.find((i) => i.id === ideaId);
  const cost = COSTS[ideaId];
  if (!idea || !cost) return undefined;
  const { symbol, side, quantity, entry, stop, max_loss } = idea;
  return {
    approval_id: `demo-${ideaId}`,
    execution_mode: "paper",
    as_of: istAt(-60_000),
    version: 1,
    gate: {
      verdict: idea.data_delayed ? "block" : "allow",
      reasons: [
        "Demo only: no safety check was run on these invented figures.",
        ...(idea.data_delayed ? ["Stale data: the price is too old, so this demo order cannot be approved."] : []),
      ],
    },
    expires_at: istAt(TTL_MS),
    order: { symbol, side, quantity, entry, stop, max_loss, ...cost },
    low_evidence: idea.low_evidence,
  };
}

/** Fits the dialog's "Not approved. " prefix. The same in every state: the demo records nothing. */
export const demoApproveAnswer: ApprovalResult = {
  status: "rejected",
  message: "Demo only: nothing was sent or recorded.",
};
