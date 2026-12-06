// PROVISIONAL: replace with `components["schemas"]` once the F13 server slice publishes OpenAPI.
// Money is a decimal string, never a number.
export type Idea = {
  id: string;
  symbol: string;
  side: "buy" | "sell";
  entry: string;
  stop: string;
  target: string;
  /** PROVISIONAL: null only for a blocked idea, which has no size. */
  quantity: number | null;
  /** PROVISIONAL: null only for a blocked idea. */
  max_loss: string | null;
  low_evidence: boolean;
  regime: string;
  data_delayed: boolean;
  why: string[];
  /** PROVISIONAL: set when a safety rule blocks the idea; it then has no size and no review. */
  blocked?: { rule: string; reason: string } | null;
};

/** PROVISIONAL: the server could not make a list; `ideas` is then empty. */
export type IdeasUnavailable = { code: string; reason: string };
export type IdeasResponse = { ideas: Idea[]; as_of: string; unavailable?: IdeasUnavailable | null };
