import type { components } from "../../api/schema";
import type { Idea } from "../../features/ideas/types";
import type { PaperPreview } from "../../features/orders/types";
import { demoIdeaList } from "./ideas";
import { istAt } from "./time";

/** As `approval_ttl_secs` in config/risk.toml. */
const APPROVAL_TTL_MS = 300_000;

/**
 * The invented pending orders, oldest first: one 30 s from expiry and one fresh. A listed row is shown without its
 * verdict, so each takes its symbol, side and quantity from a demo idea whose preview is allowed; approving a row
 * always opens the review dialog first (AC-362).
 */
const listed = [
  { id: "000000000000000000000000000000a2", ideaId: "demo-hindunilvr", ageMs: 270_000 },
  { id: "000000000000000000000000000000a1", ideaId: "demo-reliance", ageMs: 30_000 },
];

let firstReadAt: number | undefined;

/** Times are stamped at the first read and kept, so a re-read list still runs out. A reload starts again. */
export function demoApprovals(): components["schemas"]["ApprovalListDto"] {
  const from = (firstReadAt ??= Date.now());
  return {
    approvals: listed.map(({ id, ideaId, ageMs }) => {
      const { symbol, side, quantity: qty } = demoIdeaList.find((i) => i.id === ideaId)!;
      if (qty === null) throw new Error("a listed demo approval needs a sized idea");
      const expires_at = istAt(APPROVAL_TTL_MS - ageMs, from);
      return { id, symbol, side, qty, created_at: istAt(-ageMs, from), expires_at };
    }),
  };
}

/** What a preview adds to its idea: fixed per idea id, never computed. `total` is the order value without charges. */
const previewFigures = new Map<string, { approval_id: string; charges: string; total: string }>([
  ["demo-reliance", { approval_id: "demo-preview-1", charges: "31.40", total: "22800.00" }], // invented for demo
  ["demo-hdfcbank", { approval_id: "demo-preview-2", charges: "33.10", total: "24600.00" }], // invented for demo
  ["demo-infy", { approval_id: "demo-preview-3", charges: "29.80", total: "24000.00" }], // invented for demo
  ["demo-hindunilvr", { approval_id: "demo-preview-4", charges: "32.60", total: "24000.00" }], // invented for demo
  ["demo-maruti", { approval_id: "demo-preview-5", charges: "34.20", total: "24400.00" }], // invented for demo
]);

/** How old the prices of a data-delayed idea's preview are. */
const DELAYED_AGE_MS = 20 * 60_000;

/** The demo's fixed verdict for an idea. No rule is run: this only shows what each state looks like. */
function demoGate({ data_delayed, low_evidence }: Idea): PaperPreview["gate"] {
  // Delayed data is never approvable.
  if (data_delayed)
    return { verdict: "block", reasons: ["Data freshness (G15): the price data is delayed."] };
  // Going ahead on weak evidence needs the override step, which the demo does not have.
  if (low_evidence)
    return { verdict: "block", reasons: ["Evidence bar (G01): few trades; needs a typed reason."] };
  return { verdict: "allow", reasons: ["Demo only: no safety rules are run; sized for G02, G14."] };
}

/** The paper preview of one demo idea, made now from that idea's own values. Unknown id: nothing. */
export function demoPreview(ideaId: string): PaperPreview | undefined {
  const idea = demoIdeaList.find((i) => i.id === ideaId);
  const figures = previewFigures.get(ideaId);
  if (!idea || !figures || idea.blocked) return undefined;
  const { symbol, side, quantity, entry, stop, max_loss, low_evidence } = idea;
  if (quantity === null || max_loss === null) return undefined;
  const { approval_id, charges, total } = figures;
  const now = Date.now();
  return {
    approval_id,
    execution_mode: "paper",
    as_of: istAt(idea.data_delayed ? -DELAYED_AGE_MS : 0, now),
    version: 1,
    gate: demoGate(idea),
    expires_at: istAt(APPROVAL_TTL_MS, now),
    order: { symbol, side, quantity, entry, stop, max_loss, charges, total },
    low_evidence,
  };
}
