# Shortlist 5: Follow insider/promoter open-market buying (research note, 2026-12-04)
Covered: **new** (not in F8 or F8b). Research only; not a spec yet. Not investment advice.

| Item | Analysis |
|---|---|
| Idea | Company insiders (promoters, directors) must disclose their trades under SEBI's insider-trading rules. Several Indian studies found insider purchases were followed by above-normal returns, mostly within about a month (R6). Insiders know their business; open-market buying with their own money is a signal. |
| Entry / exit / stop | Proposal to test [assumptions]: disclosed open-market purchase above a rupee size threshold, by a promoter/director, excluding pledges, ESOPs, inter-se transfers; enter on the first close after the disclosure is public, only if the stock is not in a confirmed Downtrend; ATR stop; exit after 20-40 days or below the 50-day average. |
| Timeframe | Swing, about 1-2 months. |
| Best / worst regime | Best: any market, information-driven; worst: falling markets and small illiquid stocks (liquidity floor applies). |
| Data | Official NSE/BSE insider (PIT) disclosure filings with filing timestamps - new feed; liquidity floor from F11. |
| Costs | Low-medium; delivery cost about 0.28% round trip on Rs 25,000. |
| Evidence | G2, several Indian studies (NSE-IGIDR working paper on block trades by insiders; insider purchases vs future returns; own-stock purchases earning abnormal profits; one finds profits mostly within a month) (R6). Caveats: mostly pre-2015 data before the 2015 insider rules; often all insiders, not promoters only; which finding belongs to which paper was not checked. |
| Rupee risk | Standard: Rs 1,000 at the stop, Rs 25,000 cap; small caps gap more, so a strict liquidity floor matters. |
| How it fails | Disclosures arrive late (edge already priced); promoters buy to support a falling price; signal is crowded once public; few qualifying events in liquid stocks. |
| Beginner why | "Risk first: about Rs {risk}. A promoter of {symbol} bought Rs {value} of shares in the open market (disclosed {date}). Insiders know their company best, and in past Indian data such buying was often followed by gains, though not always. Wrong if it falls to Rs {stop}." |
| Verdict | **Study further**: read the full papers, check event counts in liquid stocks since 2015, then decide if a feed is worth building. |
