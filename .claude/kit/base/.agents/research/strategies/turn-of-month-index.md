# Shortlist 3: Turn-of-the-month index hold (research note, 2026-12-04)
Covered: **new** (not in F8 or F8b). Research only; not a spec yet. Not investment advice.

| Item | Analysis |
|---|---|
| Idea | Indian studies report higher index returns around the turn of the month, linked to month-end institutional buying and salary-day inflows (R5). Hold a Nifty 50 index ETF only for those few days. |
| Entry / exit / stop | Proposal to test [all numbers are assumptions]: buy at the close of the trading day N sessions before month-end (N 2-4 to test), exit at the close of trading day M of the new month (M 2-4); skip when market mode is Stand aside, Stress or No data; ATR-based stop on the ETF. Session days from the market calendar, never hardcoded. |
| Timeframe | 4-8 trading days a month; about 12 trades a year. |
| Best / worst regime | R5 (2007-2023) reports the effect across the period and stronger in small-cap indices; worst case is a month-end shock (policy, global event) inside the window. |
| Data | Daily Nifty 50 (and Nifty TRI) closes from official sources; the ETF's own price history and tracking. Cheapest data of any idea. |
| Costs | 12 round trips a year; ETF delivery charges are **not** in `config/charges.toml` yet (STT treatment of ETF units UNVERIFIED, must be looked up and cited before testing); DP fee Rs 15.34 per sell applies per scrip. The expected per-trade gain is small, so costs decide this. |
| Evidence | G2: several Indian studies agree (R5: 2023 study 2007-2023 on Nifty, Sensex and small caps; 2007 and 2004-2013 Nifty studies). Read as abstracts only: magnitude, costs and recent decay not checked. Calendar effects often fade once published. |
| Rupee risk | Rs 25,000 position cap; a 3% stop risks about Rs 750 + charges, under the Rs 1,000 limit. One position, no stock-specific gap risk. |
| How it fails | Decay after publication; costs eat a small edge; a few bad months dominate; data mining (testing many N/M pairs is many trials: record each). |
| Beginner why | "Risk first: about Rs {risk}. Around month-end the index has often risen in past Indian data, possibly because big funds and salaries put money in. This is a small, short trade on the whole market, not one company. It can fail if news hits during these days. Wrong if the ETF falls to Rs {stop}." |
| Verdict | **Study further** as a cheap falsification test (one F9 run on index data, N/M fixed in advance, 2x slippage). Expect it may fail after costs; that is a useful answer. |
