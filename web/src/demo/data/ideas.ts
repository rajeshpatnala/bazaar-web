import type { Idea, IdeasResponse } from "../../features/ideas/types";
import { istAt } from "./time";

/** Every price, size and amount in this list is invented for demo. */
export const demoIdeas: Idea[] = [
  {
    id: "idea-1",
    symbol: "RELIANCE",
    side: "buy",
    entry: "2850.00", // invented for demo
    stop: "2780.00", // invented for demo
    target: "2990.00", // invented for demo
    quantity: 8,
    max_loss: "560.00", // invented for demo
    low_evidence: false,
    regime: "Trending up",
    data_delayed: false,
    why: [
      "Demo example: the price in this made-up case has risen over several days.",
      "If the price falls to the stop, the idea is wrong and the exit takes a loss. A price gap can make it larger.",
    ],
  },
  {
    id: "idea-2",
    symbol: "HDFCBANK",
    side: "buy",
    entry: "1640.00", // invented for demo
    stop: "1595.00", // invented for demo
    target: "1730.00", // invented for demo
    quantity: 12,
    max_loss: "540.00", // invented for demo
    low_evidence: true,
    regime: "Sideways",
    data_delayed: false,
    why: [
      "Demo example: the price in this made-up case is near the bottom of its recent range.",
      "There are few similar past cases, so the evidence for this pattern is weak.",
    ],
  },
  {
    id: "idea-3",
    symbol: "HINDUNILVR",
    side: "buy",
    entry: "2420.00", // invented for demo
    stop: "2360.00", // invented for demo
    target: "2540.00", // invented for demo
    quantity: 9,
    max_loss: "540.00", // invented for demo
    low_evidence: false,
    regime: "Sideways",
    data_delayed: true,
    why: [
      "Demo example: the data behind this made-up case is old.",
      "Old prices can differ a lot from current ones, so treat these figures as out of date.",
    ],
  },
  {
    id: "idea-4",
    symbol: "MARUTI",
    side: "buy",
    entry: "12400.00", // invented for demo
    stop: "12050.00", // invented for demo
    target: "13100.00", // invented for demo
    quantity: 1,
    max_loss: "350.00", // invented for demo
    low_evidence: false,
    regime: "Trending up",
    data_delayed: false,
    why: [
      "Demo example: the price in this made-up case has moved above its recent range.",
      "It can fall back into the range. The stop limits the planned loss but a price gap can make it larger.",
    ],
  },
];

export const demoIdeasResponse = (): IdeasResponse => ({ ideas: demoIdeas, as_of: istAt(-60_000) });
