import type { components } from "../../api/schema";
import { istAt } from "./time";

/** One invented pending approval; only its times are computed. */
export const demoApprovals = (): components["schemas"]["ApprovalListDto"] => ({
  approvals: [
    {
      ...{ id: "000000000000000000000000000000a1", symbol: "RELIANCE", side: "buy", qty: 8 },
      created_at: istAt(-30_000),
      expires_at: istAt(270_000),
    },
  ],
});
