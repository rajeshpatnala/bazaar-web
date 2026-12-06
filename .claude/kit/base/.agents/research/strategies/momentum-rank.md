# Shortlist 1: Cross-sectional momentum, monthly rank (research note, 2026-12-04)
Covered: **already specified** as `momentum_rank` in `docs/strategy/F8b-candidate-strategies.md` section 1 (entry, exit, params there). This note adds only the analysis. Not investment advice.

| Item | Analysis |
|---|---|
| Idea | Stocks that rose most over 6-12 months (adjusted for volatility) have tended to keep outperforming for a few months. Who pays: slow-to-react sellers. |
| Entry / exit / stop | Month-end rank; top names above their 200-day average; exit when the rank falls out of the top group or price < 200-day average; ATR stop raised only (F8b). |
| Timeframe | Positional, monthly review; holds of months. |
| Best / worst regime | Best: steady market uptrend. Worst: sharp rebound after a fall ("momentum crash"), when past losers jump. |
| Data | Daily adjusted OHLCV for a wide liquid universe, with historical index membership (survivorship). Universe rank context is a new build (F8b decision 1). |
| Costs | About 6-12 round trips a year; delivery round trip on Rs 25,000 is about Rs 71 (0.28%) per `config/charges.toml`; short-term gains tax 20% (index.md R12, secondary). Low cost drag relative to holding period. |
| Evidence | G1: NSE builds the Nifty200 Momentum 30 index on this idea (R4, method only, not proof of profit). G2: IIMA four-factor series reports a large momentum factor return 1994-2014 (R3), but it is long-short, pre-cost, on wide portfolios, and the figure was garbled in the summary I read. |
| Rupee risk | 3 positions at most; a 3-ATR stop on a 2%-ATR stock is about 6% below entry, so about Rs 16,600 of stock for Rs 1,000 risk; with 3 names about Rs 3,000 at risk = the whole daily limit if all gap down together. |
| How it fails | Momentum crashes at market turns; 3 names instead of 30 make results far noisier than the index; crowding; rank churn raises costs; gaps through stops. |
| Beginner why | "Risk first: you could lose about Rs {risk}. {symbol} is among the strongest stocks of the last 6-12 months. Strong stocks have often stayed strong for a while, but they can also fall fast when the market turns. Wrong if it falls to Rs {stop} or drops out of the leaders at month-end." |
| Verdict | **Study further, then paper-test** (best-evidenced idea on the list). Build after the strategy registry (daily-strategist P7). Must beat simply holding a Nifty 50 index fund after costs and tax. |
