# Top 10: dev-backtest (from 229 findings, 2026-11-23; risk crate included)
1. A type carrying lot, tick or price rules validates them in its own constructor, not only in the store that loads it, and a by-date lookup's AC says which date the caller passes (signal bar or fill bar) [QUAN-265-3]
2. A record or verdict contract writes its cross-field rules as ACs with refusal tests: the verdict agrees with the figures it rests on, totals equal the sum of their parts (counts and money), windows are ordered and disjoint, and any field a later rule branches on is a typed enum, not text [SEC-264-1]
3. Folds that missed the in-sample bar or failed the gate are excluded from pooled OOS results [QUAN-91-1].
4. Pooled metrics come from the real concatenated equity curve (drawdown not 0); trial count comes from what ran, not the caller's list [QUAN-91-2, QUAN-91-3].
5. Never `round_dp` before a `> limit` compare or a metric threshold; round for display only [RISK-52-2, QUAN-87-1].
6. The trade-count gate and the trust labels count the same filtered trades [QUAN-87-2].
7. Engine takes segment, instrument kind and slippage class from the instrument, not constants; intraday square-off is at session close, not the entry bar's close [QUAN-88-2, CR-88-1].
8. Fill price is asserted exactly (next-bar open plus slippage); `Signal.valid_until` is honoured [QUAN-89-1, CR-88-3].
9. Last equity mark is taken after the run-end force-close; drawdown peak starts at starting capital [QUAN-88-4, QUAN-86-1].
10. Equity, ref price, lot and tick are derived inside the gate from the snapshot, never taken from a caller field [RISK-52-1, RISK-61-5].
