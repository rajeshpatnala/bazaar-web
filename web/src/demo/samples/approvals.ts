import type { components } from "../../api/schema";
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
