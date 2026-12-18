/** The demo ideas. Every figure is fixed here; only the list's time is computed. */
import type { Idea, IdeasResponse } from "../../features/ideas/types";
import { istAt } from "./time";

// All figures are invented for demo. Allowed sizes stay inside the limits of config/risk.toml.
export const demoIdeaList: Idea[] = [
  {
    id: "demo-reliance",
    symbol: "RELIANCE",
    side: "buy",
    entry: "2850.00", // invented for demo
    stop: "2800.00", // invented for demo
    target: "2950.00", // invented for demo
    quantity: 8,
    max_loss: "400.00", // invented for demo
    low_evidence: false,
    regime: "Trending up",
    data_delayed: false,
    why: [
      "In this invented example, the price has been moving up for several days.",
      "If it falls to the stop price, the idea is wrong and you would exit with a loss.",
    ],
  },
  {
    id: "demo-hdfcbank",
    symbol: "HDFCBANK",
    side: "buy",
    entry: "1640.00", // invented for demo
    stop: "1610.00", // invented for demo
    target: "1700.00", // invented for demo
    quantity: 15,
    max_loss: "450.00", // invented for demo
    low_evidence: false,
    regime: "Sideways",
    data_delayed: true,
    why: [
      "In this invented example, the price is near the bottom of its recent range.",
      "The price data is delayed, so these figures may be out of date.",
    ],
  },
  {
    id: "demo-infy",
    symbol: "INFY",
    side: "sell",
    entry: "1500.00", // invented for demo
    stop: "1530.00", // invented for demo
    target: "1440.00", // invented for demo
    quantity: 16,
    max_loss: "480.00", // invented for demo
    low_evidence: true,
    regime: "Trending down",
    data_delayed: false,
    why: [
      "In this invented example, the price has been moving down for several days.",
      "Few past examples match, so treat this with extra care.",
    ],
  },
  {
    id: "demo-hindunilvr",
    symbol: "HINDUNILVR",
    side: "buy",
    entry: "2400.00", // invented for demo
    stop: "2350.00", // invented for demo
    target: "2500.00", // invented for demo
    quantity: 10,
    max_loss: "500.00", // invented for demo
    low_evidence: false,
    regime: "Sideways",
    data_delayed: false,
    why: [
      "In this invented example, the price has turned up from a level where it paused before.",
      "The stop sits below that level. The price can still fall through it.",
    ],
  },
  {
    id: "demo-maruti",
    symbol: "MARUTI",
    side: "buy",
    entry: "12200.00", // invented for demo
    stop: "11950.00", // invented for demo
    target: "12700.00", // invented for demo
    quantity: 2,
    max_loss: "500.00", // invented for demo
    low_evidence: false,
    regime: "Trending up",
    data_delayed: false,
    why: [
      "In this invented example, the price has broken above its recent range.",
      "A move like this can reverse quickly, which is what the stop is for.",
    ],
  },
  {
    id: "demo-tcs",
    symbol: "TCS",
    side: "buy",
    entry: "3900.00", // invented for demo
    stop: "3850.00", // invented for demo
    target: "4000.00", // invented for demo
    quantity: null,
    max_loss: null,
    low_evidence: false,
    regime: "Sideways",
    data_delayed: false,
    blocked: {
      rule: "G07",
      reason:
        "In this invented example, the company reports results today, so new entries are blocked.",
    },
    why: ["In this invented example, the price is holding above a level where it paused before."],
  },
];

export const demoIdeas = (): IdeasResponse => ({ ideas: demoIdeaList, as_of: istAt(0) });

/** The `login` scenario's ideas answer: no list, the daily broker login has ended. */
export const demoIdeasLogin = (): IdeasResponse => ({
  ideas: [],
  as_of: istAt(0),
  unavailable: {
    code: "kite_login_required",
    reason: "In this invented example, the daily broker login has ended.",
  },
});

/** The `unavailable` scenario's ideas answer. */
export const demoIdeasNoScan = (): IdeasResponse => ({
  ideas: [],
  as_of: istAt(0),
  unavailable: {
    code: "no_scan",
    reason: "In this invented example, no scan has finished yet today.",
  },
});
