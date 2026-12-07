/** The demo account overview. Every figure is fixed here; only its time is computed. */
import type { Overview } from "../../features/overview/types";
import { demoIdeaList } from "./ideas";
import { istAt } from "./time";

export const demoOverview = (): Overview => ({
  as_of: istAt(0),
  capital: "100000.00", // invented for demo
  day_pnl: "-420.00", // invented for demo
  open_positions: 1, // invented for demo
  ideas_today: demoIdeaList.length,
  regime: "Sideways", // invented for demo
  execution_mode: "paper",
  data_delayed: false,
});

/** The `login` scenario's overview: today's profit or loss is unknown, with its reason. */
export const demoOverviewLogin = (): Overview => ({
  ...demoOverview(),
  day_pnl: null,
  unknown_reasons: { day_pnl: "In this invented example, prices need today's broker login." },
});
