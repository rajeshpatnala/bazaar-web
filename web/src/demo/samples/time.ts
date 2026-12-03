const IST_OFFSET_MS = 19_800_000;

/** The only computed demo values: a time `offsetMs` from `from`, as RFC 3339 in IST. */
export const istAt = (offsetMs: number, from = Date.now()): string =>
  new Date(from + offsetMs + IST_OFFSET_MS).toISOString().replace("Z", "+05:30");
