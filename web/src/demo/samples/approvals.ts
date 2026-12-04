import type { components } from "../../api/schema";
import type { Idea } from "../../features/ideas/types";
import type { PaperPreview } from "../../features/orders/types";
import { demoIdeaList } from "./ideas";
import { istAt } from "./time";

const startedAt = Date.now();

/** One invented pending approval; its times are computed once, when the demo module loads. */
export const demoApprovals = (): components["schemas"]["ApprovalListDto"] => ({
  approvals: [
    {
      ...{ id: "000000000000000000000000000000a1", symbol: "RELIANCE", side: "buy", qty: 8 },
      created_at: istAt(-30_000, startedAt),
      expires_at: istAt(270_000, startedAt),
    },
  ],
});

/** What a preview adds to its idea: fixed per idea id, never computed. `total` is the order value without charges. */
const previewFigures = new Map<string, { approval_id: string; charges: string; total: string }>([
  ["demo-reliance", { approval_id: "demo-preview-1", charges: "31.40", total: "22800.00" }], // invented for demo
  ["demo-hdfcbank", { approval_id: "demo-preview-2", charges: "33.10", total: "24600.00" }], // invented for demo
  ["demo-infy", { approval_id: "demo-preview-3", charges: "29.80", total: "24000.00" }], // invented for demo
  ["demo-hindunilvr", { approval_id: "demo-preview-4", charges: "32.60", total: "24000.00" }], // invented for demo
  ["demo-maruti", { approval_id: "demo-preview-5", charges: "34.20", total: "24400.00" }], // invented for demo
]);

/** As `approval_ttl_secs` in config/risk.toml. */
const PREVIEW_TTL_MS = 300_000;

/** How old the prices of a data-delayed idea's preview are. */
const DELAYED_AGE_MS = 20 * 60_000;

/** The demo's fixed verdict for an idea. No rule is run: this only shows what each state looks like. */
function demoGate({ data_delayed, low_evidence }: Idea): PaperPreview["gate"] {
  // Delayed data is never approvable.
  if (data_delayed)
    return {
      verdict: "block",
      reasons: [
        "Data freshness (G15): the price data for this idea is delayed, so it cannot be approved.",
      ],
    };
  // Going ahead on weak evidence needs the override step, which the demo does not have.
  if (low_evidence)
    return {
      verdict: "block",
      reasons: [
        "Evidence bar (G01): too few tested trades. In paper mode this can only go ahead as exploratory, with a typed reason and a smaller size.",
      ],
    };
  return {
    verdict: "allow",
    reasons: [
      "Demo only: no safety rules are run here. This invented size is set to fit the per-trade risk (G02) and position value (G14) limits.",
    ],
  };
}

/** The paper preview of one demo idea, made now from that idea's own values. Unknown id: nothing. */
export function demoPreview(ideaId: string): PaperPreview | undefined {
  const idea = demoIdeaList.find((i) => i.id === ideaId);
  const figures = previewFigures.get(ideaId);
  if (!idea || !figures) return undefined;
  const { symbol, side, quantity, entry, stop, max_loss, low_evidence } = idea;
  const { approval_id, charges, total } = figures;
  const now = Date.now();
  return {
    approval_id,
    execution_mode: "paper",
    as_of: istAt(idea.data_delayed ? -DELAYED_AGE_MS : 0, now),
    version: 1,
    gate: demoGate(idea),
    expires_at: istAt(PREVIEW_TTL_MS, now),
    order: { symbol, side, quantity, entry, stop, max_loss, charges, total },
    low_evidence,
  };
}
