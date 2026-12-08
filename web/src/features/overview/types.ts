// PROVISIONAL: replace with `components["schemas"]` once the F13 server slice publishes OpenAPI.
// Money is a decimal string; the server supplies every figure, the UI computes nothing.
export type Overview = {
  as_of: string;
  /** PROVISIONAL: null when unknown; `unknown_reasons.capital` then says why. */
  capital: string | null;
  /** PROVISIONAL: null when unknown; `unknown_reasons.day_pnl` then says why. */
  day_pnl: string | null;
  open_positions: number;
  ideas_today: number;
  regime: string;
  /** Server mode; the practice label shows only when this is "paper". */
  execution_mode: string;
  data_delayed: boolean;
  /** PROVISIONAL: one plain-text reason for each null figure. */
  unknown_reasons?: { capital?: string; day_pnl?: string } | null;
};
