# Shortlist 4: Post-results drift (price-reaction proxy) (research note, 2026-12-04)
Covered: **already specified** as `results_drift` in `docs/strategy/F8b-candidate-strategies.md` section 4. This note adds only the analysis. Not investment advice.

| Item | Analysis |
|---|---|
| Idea | After strong results, prices have tended to keep adjusting for weeks. We cannot see the earnings surprise (paid data), so we use the market's reaction on results day as the proxy. |
| Entry / exit / stop | F8b: big up day with high volume on results, enter only on a later close above it; stop under the reaction-day low; exit below the 20-day average or after 40 days. |
| Timeframe | Swing, 20-40 trading days. |
| Best / worst regime | Best: market Up, stock Up after good results. Worst: falling market; results gaps both ways. |
| Data | Daily OHLCV plus an **official results-date feed** (NSE/BSE announcements, with release time to avoid look-ahead) - new build (daily-strategist P6). |
| Costs | Few trades; delivery cost about 0.28% round trip on Rs 25,000 (`config/charges.toml`). Low drag; the wide stop is the bigger issue. |
| Evidence | G2: Nifty 500 study 2002-2017 found drift after positive surprises (F8b S6); G3 blog supports (F8b). Our proxy is weaker than the studied surprise measure. |
| Rupee risk | Stop below a big reaction day is often far (6-10%), so Rs 1,000 buys only Rs 10,000-16,000 of stock; next results are outside the 40-day hold in most cases, but must be checked. |
| How it fails | Reaction reverses ("sell the news"); few trades a year, so Low evidence for a long time; proxy misses the real surprise; market falls drag everything. |
| Beginner why | "Risk first: about Rs {risk}. {symbol} jumped on strong results on {date} and has held the gain. Prices have often kept adjusting for some weeks after good news, but not always. Wrong if it falls to Rs {stop}." |
| Verdict | **Study further**; build only after the results-date feed exists, since the same feed also protects every other strategy (results-in-hold rule). |
