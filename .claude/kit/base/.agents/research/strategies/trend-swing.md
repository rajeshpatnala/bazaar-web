# Shortlist 2: Trend swing (breakout or pullback in an uptrend) (research note, 2026-12-04)
Covered: **already specified and built (disabled)** as `donchian_breakout` and `trend_pullback` in `docs/strategy/F8-first-strategies.md` sections 3-4. Treated here as one family. Not investment advice.

| Item | Analysis |
|---|---|
| Idea | In a stock that is already rising, buy either the break above a recent high or the bounce after a short dip; let the stop handle being wrong. |
| Entry / exit / stop | See F8 (20-day channel break with volume, or dip to the 20-day average then a close above the prior high; ATR stops; exit channel / 50-day average / time stop). |
| Timeframe | Swing: days to a few weeks (time stops 15-60 bars). |
| Best / worst regime | Best: market and stock Up, calm or normal swings. Worst: sideways markets (false breakouts, many small losses) and sudden crashes (gaps through stops). |
| Data | Daily adjusted OHLCV; have it (F3/F12). |
| Costs | Delivery round trip about Rs 71 on Rs 25,000 (0.28%) or about Rs 38 on Rs 10,000 (0.38%) (`config/charges.toml`); plus slippage. Per-trade cost is about 0.04-0.07 R at full risk; fine unless trades get frequent and small. |
| Evidence | Weak for India specifically. G2: an Indian moving-average study found short-window rules' gains vanish after costs (R16). The breakout/pullback ideas rest mostly on non-India trend literature and practitioner use; F9 must decide on Indian data. |
| Rupee risk | Stops are usually 4-6% below entry, so the Rs 1,000 risk and the Rs 25,000 cap meet near a 4% stop; a 10% gap on a full position is about Rs 2,500. |
| How it fails | Ranges, crowded breakouts reversing, gaps on results, giving back open profit before the exit triggers, overlap between the two (same trade counted twice if not de-duplicated). |
| Beginner why | F8 Why texts (risk first, setup, market, wrong-if, exit plan). |
| Verdict | **Paper-test later**, after F9 runs on real data (daily-strategist P0). Keep only the one of the two that passes, unless both add expectancy on different trades. |
