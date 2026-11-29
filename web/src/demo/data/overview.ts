import type { Overview } from "../../features/overview/types";
import { demoIdeas } from "./ideas";
import { istAt } from "./time";

export const demoOverview = (): Overview => ({
  as_of: istAt(-60_000),
  capital: "100000.00", // invented for demo
  day_pnl: "-425.00", // invented for demo
  open_positions: 1,
  ideas_today: demoIdeas.length,
  regime: "Sideways",
  execution_mode: "paper",
  data_delayed: false,
});
