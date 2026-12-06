# Trader playbook: review, priorities and how to use the strategies (market-strategist, 2026-12-04)

Status: **research and planning only.** No source, config, spec, branch or PR. Challenges `index.md`, `daily-strategist.md` and the five shortlist notes in this folder.
**Not investment advice. The app is a personal analysis tool and is not SEBI-registered. No strategy here is proven on our data; every one of them loses money in some markets.**
Notation: **[A]** = assumption or unproven number (to test or confirm). **[S-n]** = source list at the end. Config values read 2026-12-04 from `config/risk.toml` and `config/charges.toml`.
Account: Rs 1,00,000 paper; 1% = **Rs 1,000 risk per trade**; daily loss Rs 3,000; weekly Rs 6,000; max 3 open positions; max Rs 25,000 per position; total open risk 3%; 2 losses in a row = cool-off; sector cap 30%.

## 0. The trader's frame (read this first)
1. **The real enemy at Rs 1 lakh is not a bad strategy, it is costs, gaps and too few trades.** Every idea here is an overnight (delivery) trade, so the worst losses happen while the market is closed and no stop can act.
2. **All-in cost of one trade is about 0.08-0.09R** (worked below). An idea that is "a little better than random" is a loser after costs. Handbook rule: gross edge must be at least about 3x the round-trip cost, i.e. **gross expectancy of roughly 0.25R or more** [A, derived from the handbook's 3x rule].
3. **Rupee economics are small.** Illustration only [A]: 40 trades a year at +0.15R net = Rs 6,000 a year before tax, about Rs 4,800 after 20% short-term gains tax. A paid Kite Connect data plan is Rs 500 a month = Rs 6,000 a year [S-2]. At this size, **year one is about building a proven process, not income.** If the strategies cannot beat simply holding a Nifty 50 index fund after costs and tax, "don't trade" is the right answer.
4. **Evidence must be for the thing we will actually trade**: long-only, 1-3 stocks, Rs 25,000 cap, sector cap, Indian data, after costs. Evidence for a 30-stock long-short factor portfolio does not transfer automatically.

### Cost of one trade at the owner's size (from `config/charges.toml` + F9 slippage policy; illustrative)
| Item | Rs 20,000 position (5% stop, Rs 1,000 risk) | Source |
|---|---|---|
| STT 0.1% buy + 0.1% sell | Rs 40 | charges.toml (Zerodha page, owner-pasted 2026-11-20) |
| Stamp 0.015% on buy | Rs 3 | charges.toml |
| Exchange + SEBI + GST | about Rs 2 | charges.toml |
| DP fee per sell (flat) | Rs 15.34 | charges.toml `[dp]` |
| Slippage: entry 0.05%, stop exit 0.10% | Rs 10 + Rs 20 | `docs/strategy/F9-backtest-policy.md` section 1 |
| **Total for a losing trade** | **about Rs 90 = 0.09R** | |
Brokerage on delivery is zero in the rate set used. Index ETF trades are cheaper: STT on equity ETFs is 0.001% on the sell side only for delivery [S-4], but `charges.toml` has **no ETF rate set yet**, so no ETF backtest can count until one is added with source and `verified_on`.

### Gap arithmetic (why "1% risk" is not the worst case)
Illustrative [A]: 18 shares bought at Rs 805 with a stop at Rs 755 (planned loss Rs 900 + costs). Bad news overnight, the stock opens 12% lower at about Rs 708. The stop fills at the open, not at Rs 755 (F9 fill rule). Loss = (805 - 708) x 18 = **Rs 1,746, about 1.75R**. Three positions doing this on the same day = more than the Rs 3,000 daily limit, and the limit cannot stop it because the loss happened at the open. **Gap risk is managed only by: fewer correlated positions, no holding through results, and liquid stocks without tight price bands.**

## 1. Review of each strategy

### 1.1 Verdict table
| # | Strategy | Verdict | How it really loses money | Costs and slippage at Rs 1 lakh | Gap risk | Evidence quality |
|---|---|---|---|---|---|---|
| 1 | **Trend swing** (F8 `donchian_breakout` + `trend_pullback`, one family) | **KEEP + CHANGE** (test first) | Many small losses in sideways markets (breakouts that fail the next day), then one or two winners must pay for them. Giving back open profit before the exit triggers. Crowded breakouts reversing. Strategy hopping: holding a failed breakout "as a momentum stock" | About 0.09R per trade; at 40-60 trades a year [A] costs eat 4-5R a year. Fine only if gross expectancy is well above 0.25R [A] | **High**: results gaps, sector news. Stops 4-7% below entry; a 10% gap is about 2R | **Weak for India**: one Indian MA-rule study found short-window rule gains vanish after costs (index R16); the rest is non-India literature and practitioner habit. Already built, so F9 on our data is the cheapest real evidence |
| 2 | **Momentum rank** (F8b, monthly) | **KEEP + CHANGE** (third; start data work now) | **Momentum crash**: the leaders fall hardest when the market turns. Nifty200 Momentum 30 fell about 30-32% from Sep 2024 to Mar/Apr 2025 [S-3]. With only 3 names the swings are far larger than the index. Leaders cluster in one or two sectors, so the 30% sector cap blocks most of the top list | Lowest cost per year (few trades), but stops are wide (about 3 ATR, 6-8%), so positions are only about Rs 13,000-16,000 [A] and much cash sits idle | **High and correlated**: all 3 names are "the same trade" in a sell-off | **Best for the factor** (NSE index method, IIMA factor series), **but for 30 names or long-short, pre-cost**. Our 3-name, sector-capped, long-only version is **untested** |
| 3 | **Turn-of-month index** (new, Nifty 50 ETF) | **CHANGE**: keep as a cheap falsification test and pipeline shake-down, **not** as a money maker | The effect may have faded or be too small after costs; one bad month-end shock wipes out several months; testing many entry/exit day pairs finds a "best" pair by chance | ETF round trip about Rs 46 on Rs 25,000 (0.18%) incl. slippage [A, see 3.6 example]. Edge in rupees is tiny: even an optimistic +0.5% a month [A] is about Rs 80 a month net | **Low per name** (no company news), but market-wide gaps still hit | G2: several Indian studies, latest 2007-2023 on Nifty/Sensex, stronger in small caps [S-5]. **No study found that tests it after costs.** Only abstracts read |
| 4 | **Post-results drift** (F8b) | **PARK** (keep the spec; no build until a legal results-date source exists) | Reaction reverses ("sell the news"); the price-reaction proxy is weaker than the earnings-surprise measure the study used; very few signals in liquid stocks, so evidence takes years | Low per year; wide stop below the reaction day (6-10%) means small positions | **Medium**: the next results are usually after the hold, but sector news still gaps | One good G2 Indian study (Nifty 500, 2002-2017) for a different measure. **Data blocker**: NSE's terms forbid automated collection from its website [S-6]; a licensed feed or owner-downloaded files are the only clean routes |
| 5 | **Insider/promoter buying follow** (new) | **DROP for now** (keep as a written idea, revisit only if 1-4 fail) | Disclosure reaches the market days after the trade (rules: insider to company, then company to exchange [S-7]; exact day counts **unverified**), so the edge may be priced; promoters buy to "support" a falling price; qualifying events in liquid stocks are rare; buying clusters right after results (trading-window rules), so it overlaps strategy 4 | Normal delivery cost | **High**: smaller companies, thinner trade | **Old and mixed**: mostly pre-2015 data (before the 2015 insider rules), often all insiders, not promoters only; which paper found what was not checked. Same data-legality blocker as 4 |
| 6 | Bollinger reversion (F8, built) | **KEEP as test-only, default off** | Buys falling stocks in a "range" that turns out to be the start of a downtrend; small targets | Targets near 1.2-1.5R, so 0.09R costs are a big share | Medium (short holds) | Mixed G2. Free to test in the same F9 batch as 1; use only if it passes **and** its trades are not correlated with trend swing |

### 1.2 Specific changes I want before testing (each is a pre-registered rule, not a tuning knob)
| Strategy | Change | Why (trader reason) |
|---|---|---|
| Trend swing | **One family, one position per stock**; breakout and pullback signals on the same stock = one idea; F9 reports them separately and together | Two names for one bet doubles the risk on one stock |
| Trend swing | **Universe filter**: liquidity floor (F11, Rs 10 crore median value) **plus** exclude stocks under ASM/GSM surveillance and stocks in the 2% or 5% price band [S-8] | A stock locked at its lower band cannot be sold: the stop simply does not fill. Stocks with derivatives have no fixed band (10% daily operating range) [S-8] |
| Trend swing | **Exit before known results** (already Q-2 (a) in daily-strategist) and no entry if results fall inside the planned hold (G07) | Results are the single largest scheduled gap risk |
| Trend swing | Optional single variant: "within 5% of 52-week high" filter on breakouts (counts as trial 2) [A] | Folds the F8b `high52_leader` idea in without a new strategy |
| Momentum | Test the **tradeable version**: 3 slots, Rs 25,000 cap, sector cap 30%, monthly, ATR stop, market not Down | The index version's results say nothing about 3 names with a sector cap |
| Momentum | **Point-in-time universe from bhavcopy archives** (every stock that traded that day, ranked by traded value), not today's index members | Removes survivorship bias without needing historical index membership (whose legal source is unclear) |
| TOM | Fix **one** entry/exit pair before looking at data [A: buy at the close of the 2nd-to-last trading day, sell at the close of the 3rd trading day of the new month]; report any other pairs as extra trials | Calendar effects are easy to over-fit by trying day pairs |
| TOM | Must beat **both** cash and "hold the ETF all month" on a risk-adjusted basis | Holding the index all the time captures the same days plus the rest; TOM only makes sense if it gives most of the return with much less time in the market |
| All | Report **"losses worse than 1.5R"** count and size (gap losses) as a first-class backtest output | Average R hides the gap tail that breaks the daily limit |
| All | **Portfolio-level backtest** with the real gate (3 slots, sector cap, lockouts, ranking) after single-strategy runs | Which 3 of 15 signals you take changes the result; the per-instrument backtest is evidence for a different strategy (tech lead to confirm whether F9 supports this) |

### 1.3 Missed or wrongly rejected
- **Nothing in the reject list should come back.** Intraday, gap trading, chart-pattern systems, buyback arbitrage, IPO flips, pairs: I agree with every rejection (index section 4).
- **F&O "later phase" is effectively "not at this size".** Illustrative [A, strike interval and lot from the instrument master]: a 50-point Nifty bull put spread with a lot of 65 has a gross width of Rs 3,250; after a typical credit the max loss is still well above Rs 1,000. So no defined-risk spread fits 1% risk until capital is several times larger. Say this plainly to the owner instead of "later".
- **Missed benchmark: index trend hold** (hold a Nifty 50 ETF while Nifty closes above its 200-day average, else cash). Not a strategy slot; a **second benchmark** that every strategy must beat, because it is what a careful beginner could do with almost no effort. Evidence for India: none gathered (G3 at best) [A].
- **Missed risk controls** (not strategies): ASM/GSM and price-band exclusion (above); **live stop mechanics**: on Zerodha a GTT stop triggers once and places a same-day limit order; if it does not fill (gap, lower band) it is not retried, and sell GTTs on holdings need eDIS/DDPI authorisation [S-1]. Paper must model "stop triggered, not filled" for banded stocks, otherwise paper results are too kind.
- **Missed cost: data subscription** (Rs 500 a month for Kite Connect data [S-2]) versus the free exchange bhavcopy for end-of-day bars.

## 2. Priority order and the scoring behind it
Scores 1 (bad) to 5 (good), my judgement as a trader [A]; weights are mine [A]. "Evidence" means evidence for **our tradeable version**, not for the idea in general.

| Criterion (weight) | Trend swing | Turn-of-month | Momentum rank | Bollinger (test-only) | Results drift | Insider follow |
|---|---|---|---|---|---|---|
| Evidence for our version (25%) | 2 | 3 | 3 | 2 | 3 | 2 |
| Fit for Rs 1 lakh, 3 slots, cost drag (15%) | 4 | 2 | 3 | 3 | 3 | 3 |
| Gap and tail risk control (15%) | 3 | 4 | 2 | 3 | 2 | 2 |
| Build and data cost, legality (20%) | 5 | 4 | 2 | 5 | 1 | 1 |
| Speed to 30 / 50 trades (15%) | 5 | 3 | 2 | 4 | 2 | 1 |
| Beginner can run it calmly (10%) | 4 | 5 | 5 | 3 | 3 | 3 |
| **Weighted score** | **3.70** | **3.40** | **2.70** | **3.30** | **2.30** | **1.90** |

**Priority (test order):**
1. **Trend swing: test first.** Already built (disabled), data already in the pipeline, most trades per year so the fastest honest answer, and the F9 run also proves the whole data -> backtest -> evidence-label chain. I expect a real chance it **fails** after costs in India; a clear "no" is a good outcome. Run Bollinger in the same batch because it is free, but it stays off unless it passes and diversifies.
2. **Turn-of-month: second, in parallel if capacity allows.** Cheapest new build (one index, one ETF, a calendar rule). It is ranked high for testability, **not** for money: even if it passes, the rupee gain is tiny at this size. Its real value is a quick yes/no and a monthly-calendar code path that momentum will reuse.
3. **Momentum rank: third, but start its data work now.** It has the strongest economic story and would matter most if our version works; it is ranked lower only because of the big build (universe rank context, point-in-time universe) and slow evidence. Expect 30% drawdowns in the factor itself [S-3].
4. **Results drift: parked** until a legal results-date source exists (the same source is needed anyway for the "exit before results" rule).
5. **Insider follow: dropped for now.**
Score note: Bollinger scores above momentum only because it is already built; it is not a priority for paper, only a free test.

## 3. Usage plan

### 3.1 Which strategy in which market condition (uses daily-strategist market modes)
| Market mode (Nifty 50, closed bars) | Trend swing | Momentum (when built) | Turn-of-month | Bollinger (only if it passes) | New entries / open positions |
|---|---|---|---|---|---|
| **Normal** (Up, calm or normal swings) | On (breakout and pullback) | On at month-end | On in its window | Off (trend strategies get the slots) | Up to 3 new a day (G18); max 3 open |
| **Careful** (Up with High swings, or Range) | Pullback only in stocks still Up; breakouts off in a Range market (false breaks) | Hold existing; new names only from the top half of the list | On if backtest supports this mode (pre-register) | On only for stocks in Range, low/normal swings | **Proposal: max 2 open, 1 new a day, normal 1% risk** [A, owner Q-4 below] |
| **Stand aside** (Down, Range with High swings, Mixed) | Off | No new names; holdings keep stops | Off | Off | **None**; exits and stop raises only |
| **Stress** (breakdown flag) | Off | No new names | Off | Off | None; break-even stop once open profit >= 1R (daily-strategist A-5) |
| **No data** | Off | Off | Off | Off | None; "No trade today" with the reason |

### 3.2 Capital and risk split (once more than one strategy is in paper)
| Item | Plan | Notes |
|---|---|---|
| Risk per trade | Rs 1,000 max (1%), less the charges buffer | Gate G02; never rounded up |
| Position size | Rs 25,000 max (25%) | Binds when the stop is closer than 4% |
| Open positions | 3 max; **in paper use all 3** (evidence comes faster); **first live months: 2 stock positions + 1 index slot** [A, owner Q-5] | Fewer correlated stocks = smaller gap days |
| Total open risk | Rs 3,000 max (3%) | Gap days can exceed it; see section 0 |
| Slots | Slot 1-2: stock ideas (trend swing, later momentum). Slot 3: any strategy; turn-of-month uses it only if it is free in the window | No strategy owns a slot permanently; a fixed split wastes slots when one strategy has no signals |
| Same sector | Effectively 1 full-size position per sector (two Rs 20,000 positions = 40% > 30% cap); two small momentum positions may fit | Momentum leaders cluster by sector, so expect blocks |
| Idle cash | Typically Rs 40,000-60,000 uninvested [A] | Normal. What to do with idle cash is an owner/adviser question, not a strategy |

### 3.3 Conflicts between strategies and the rule for each
| Conflict | Rule |
|---|---|
| Breakout and pullback fire on the same stock | One idea, one position (family dedupe, F11) |
| Stock already held by trend swing appears in the momentum top list | No adding (no pyramiding). The position **keeps its original exit rule**. Switching a losing breakout to "it's a momentum stock now" is how beginners avoid stops |
| More ideas than free slots | Order: higher evidence label first (Provisional before Low evidence), then score; ties within 3 points shown as similar and the owner picks one. **Never sell a working position to make room** |
| Month-end: momentum rebalance and turn-of-month entry on the same evening | Exits first, then momentum, then turn-of-month only if a slot and open-risk room remain |
| Index ETF plus 2 stock positions | The ETF moves with the whole market, so it adds to the same downside; it counts fully in open risk and the correlation check (G05) |
| Results drift (if ever built) vs "exit before results" | Compatible: it enters after results; it must still exit before the next results |
| Daily-loss lockout hit by a gap at the open | New entries locked for the day; exits and stop raises still allowed |

### 3.4 Daily routine (trader version; about 20 minutes in the evening, 5-10 in the morning)
| When | What the owner does | What he does NOT do |
|---|---|---|
| Evening, after end-of-day data is in | Read the market line and mode. Review each open position's proposal (hold / exit at next open / raise stop) and approve or reject. Read "Ideas for tomorrow" (rupee risk first) and queue at most as many as there are free slots | Look at intraday charts, news channels or tips; change any rule |
| Morning, entry window (after the first minutes settle [A, daily-strategist Q-1]) | Approve or skip each queued idea when the ticket shows the live price inside the entry zone. If price opened above the zone: **skip, never chase** | Enter anything not planned the evening before |
| During the day | Nothing. Stops are standing orders. Alerts only | Watch the screen, move a stop down |
| After a stop hit | Write the journal line (what, why, rule followed?) | Re-enter the same stock the same day (G17 lockout) |

### 3.5 Weekly and monthly routine
| When | Owner does |
|---|---|
| **Weekly (Saturday, about 30 minutes)** | Read the week report: rupee P&L, R per trade, rules fired, slippage vs model. **Check board-meeting / results dates for every held stock** (by hand until a legal source exists) and mark exits needed next week. Write 3 lines: what went to plan, what did not, one lesson. No rule changes on weekends |
| **Month-end (last trading day evening)** | Momentum rebalance proposals (when built); turn-of-month entry if it is in paper; strategy health lights (green / watch / suspended); compare with "held the Nifty 50 index fund" and "index trend hold" benchmarks |
| **Quarterly** | Re-run backtests on new data with frozen parameters; decide promotions and retirements (owner) |

### 3.6 Worked examples (all prices are made up round numbers for illustration, not real quotes)
**Example 1: sizing a breakout.** Stock A closes at Rs 800 above its 20-day high with strong volume; market mode Normal. Entry zone Rs 800-805, ATR Rs 20, stop 2.5 ATR below the zone top = Rs 755 (distance Rs 50, 6.2%). Risk budget Rs 1,000 minus Rs 60 charges buffer = Rs 940 -> 18 shares = Rs 14,490 (under the Rs 25,000 cap). Why panel opens with: "If this goes wrong you could lose about Rs 970 including about Rs 70 costs and slippage, about 1% of your Rs 1,00,000."
**Example 2: the gap.** Same trade; overnight bad news; opens at Rs 708. Stop fills at the open: loss about Rs 1,750 + costs (about 1.8R). Journal: "Gap through stop; rule followed; this is the known risk of overnight trades." Nothing to fix unless results were due (then the miss was not exiting before results).
**Example 3: four ideas, one free slot.** Two positions open. Evening scan passes four ideas: B (breakout, score 62, Low evidence), C (pullback, 60), D (breakout, same sector as a held stock, blocked by G05), E (pullback, score 48). Show B and C as "similar" (within 3 points), D in Blocked with "sector limit", E collapsed under "also passed". Owner queues one. If both B and C open above their zones next morning: no trade, which is fine.
**Example 4: a bad day.** Two stops hit before noon: losses Rs 950 and Rs 1,020. Two losses in a row -> cool-off until end of session (G08); daily loss Rs 1,970 of Rs 3,000. The third position keeps its stop. No new ideas today, and none "to win it back".
**Example 5: month-end evening.** One trend position open (Rs 900 at risk). Momentum (when built) proposes one name, Rs 14,000 position, Rs 1,000 risk. Turn-of-month window opens: ETF illustrative price Rs 250, 100 units = Rs 25,000, stop 2.5% below = Rs 243.75, risk Rs 625 + about Rs 46 costs. Total open risk would be Rs 900 + Rs 1,000 + Rs 671 = Rs 2,571 (under Rs 3,000) -> allowed; three positions now all fall together in a market drop, which the owner must accept or skip the ETF.
**Example 6: results inside the hold.** Stock F held 6 days, up 1.2R. Weekly check shows a board meeting for results in 4 trading days. Proposal: exit before it. The owner may feel he "leaves money on the table"; the rule exists because one results gap can cost 2-3R.

## 4. Roadmap: backtest -> paper -> trusted
### 4.1 Stages, gates and kill rules (thresholds from `risk.toml [gate.evidence]` and the readiness bar unless marked [A])
| Stage | Pass gate (all rows) | Kill rule (stop work on this version) | Data needed (legal only) | Rough time [A] |
|---|---|---|---|---|
| **0. Data ready** | Daily bars corporate-action adjusted; `lookahead_` tests pass; point-in-time universe built; Nifty 50 price and TRI history; ETF history and an **ETF rate set in charges.toml** (source + verified_on); event-date list for the test period | Missing adjustments or survivorship cannot be fixed -> that strategy is not tested | NSE bhavcopy archives (owner-run `import-bhavcopy`) or Kite historical (paid plan [S-2]); niftyindices.com index history (manual download); corporate actions from exchange filings (owner download) | 2-4 weeks |
| **1. Single-strategy backtest (F9)** | >= 30 pooled out-of-sample trades; profit factor >= 1.3 and expectancy >= 0.1R **after costs**; walk-forward ratio >= 0.5 and >= 60% folds profitable; +-20% parameter plateau; max drawdown <= 10%; several sectors. **Extra [A]:** gross expectancy >= about 0.25R; still > 0 at 2x slippage; positive after 20% tax; beats both benchmarks; gap-loss tail reported | Fails any row -> version rejected. **Max 3 pre-registered variants per strategy [A]**; after that, drop the strategy instead of tuning | As stage 0 | 1-2 weeks per strategy |
| **2. Portfolio backtest** | All passing strategies together under the real gate (3 slots, sector cap, lockouts, ranking): drawdown <= 10%, still beats benchmarks, lockout days rare [A: under 1 day a month] | Portfolio fails while singles pass -> run only the best single strategy | Same | 2-4 weeks (tool gap to confirm with tech lead) |
| **3. Paper** | Readiness bar: >= 40 trading days **and** >= 50 closed paper trades; net expectancy > 0, profit factor >= 1.3, drawdown within 10%, 0 hard-limit breaches, journal >= 95%, override rate <= 10%, paper slippage within model tolerance; each strategy >= 30 trades for its own label | **Watch**: rolling 20-trade net expectancy < 0 [A]. **Suspend**: drawdown > 1.5x its backtest max or > 10% of capital; losing streak beyond backtest 99th percentile; slippage > 2x model. **Retire**: frozen-parameter re-test fails | Live quotes at approval time (Kite; paid plan likely needed, confirm); results dates for held stocks (weekly manual check) | 4-9 months [A] (trend swing maybe 4-8 paper trades a month [A]) |
| **4. Small live (owner opt-in only)** | Everything in stage 3, on live results, plus the semi-auto checklist (stop orders at the broker verified, eDIS/DDPI for sell GTTs [S-1], kill-switch drill) | Same kill rules; plus live vs paper slippage > 2x | Same | Earliest about mid-2027 for trend swing [A]; momentum later |
| **Trusted** | >= 100 out-of-sample trades across at least 2 market regimes, all rows pass | Any monthly decay trigger | | 1-2 years [A] |

### 4.2 Timeline sketch [A, everything here is a guess]
| Month from now | Trend swing | Turn-of-month | Momentum |
|---|---|---|---|
| 0-1 | Data ready + F9 run | ETF rate set + spec + F9 run | Point-in-time universe from bhavcopy (shared with others) |
| 1-2 | Portfolio test; if pass, paper | Pass -> paper (12 trades a year, so its own label stays "Low evidence" for 2+ years in paper; its backtest is what counts) | Rank context build |
| 2-9 | Paper to 50 trades | Paper | F9 run, then paper if it passes |
| 9+ | Owner decides on small live | Probably never worth a live slot alone [A] | Paper |

## 5. Where I disagree with `daily-strategist.md`, and questions for the owner

### 5.1 Disagreements
| # | daily-strategist says | I say | Why |
|---|---|---|---|
| D1 | Momentum is the best-evidenced idea (index rank 1) | Agree on the **factor**, not on **our version**; rank it third for testing | Evidence is for 30 names or long-short, pre-cost; ours is 3 names, sector-capped, long-only |
| D2 | Careful mode: halve risk to Rs 500 and 1 new entry a day | Cut the **number** of positions (max 2 open, 1 new a day), keep 1% risk | ATR stops already shrink positions when swings are high; the problem in Range markets is false signals, not size. Both are tightenings; owner picks (Q-4) |
| D3 | Switchboard: Bollinger "On" in Normal | **Off by default**; on only if it passes and its trades are not correlated with trend swing | It competes for the same 3 slots with weaker evidence |
| D4 | Q-6: recommend the app fetches data on a schedule from official APIs | **Owner-run import of exchange files for now**; automatic fetch only through a paid official API | NSE terms forbid automated collection from its website without written consent [S-6]; the Kite data plan costs Rs 500 a month [S-2], a large share of any edge at Rs 1 lakh |
| D5 | Results dates: "warn" when the feed is missing | **Weekly manual check of held stocks** until a legal source exists; treat it as a must-have for every strategy | Board-meeting intimation comes days before results (2 working days or 5 days; sources conflict, verify on sebi.gov.in) and results arrive within 45 days of quarter end [S-9]: a weekly check catches them |
| D6 | Stop is a standing order from entry (A-4) | True in paper; **live needs a design**: a Zerodha GTT triggers once into a same-day limit order and is not retried [S-1] | Paper must model "triggered but not filled", or paper is too kind |
| D7 | Not covered | Add ASM/GSM and 2%/5% price-band exclusion, portfolio backtest, gap-tail reporting, data-cost line, point-in-time universe | See 1.2 and 1.3 |
| D8 | Ideas list shows up to 5 (`scanner.max_results`) | Show only as many ideas as free slots; the rest collapsed under "also passed" | Five shiny ideas and one slot invites second-guessing; the scanner value can stay, the screen changes (owner Q-6) |

### 5.2 Questions for the owner (plain language; my recommendation in bold)
1. **Which strategy do we test first?** (a) trend swing, already built; (b) momentum, best research but a big build; (c) turn-of-month, cheapest new one. **Recommend (a), with (c) alongside if the team has room; start momentum's data work now.**
2. **Data: pay Rs 500 a month for Kite data now, or use the free exchange daily files that you import yourself?** (a) pay now; (b) free files for backtests and paper, pay only when live quotes are needed. **Recommend (b)**, after the tech lead confirms whether paper approvals need live quotes (if yes, the fee starts with paper).
3. **Results dates: until there is a legal automatic source, will you check the board-meeting dates of the stocks you hold once a week (about 5 minutes)?** (a) yes, plus an app warning; (b) pay for a licensed data feed (cost unknown); (c) skip. **Recommend (a).** Skipping means the biggest gap risk goes unwatched.
4. **When the market is weaker ("Careful"), fewer trades or smaller trades?** (a) fewer: max 2 open, 1 new a day, normal risk; (b) smaller: Rs 500 risk each. **Recommend (a).** Both are stricter than today, so both need your yes and new settings.
5. **When you first go live, start at half size (Rs 500 risk) and 2 stock positions for the first 30 live trades?** (a) yes; (b) no, full size from day one. **Recommend (a)**: real money feels different and live fills are worse than paper.
6. **How many ideas should the screen show when only one slot is free?** (a) all that passed (up to 5); (b) only as many as free slots, the rest behind "show more". **Recommend (b).**
7. **Drop insider-buying and park results-drift until data is sorted?** (a) yes; (b) keep researching both now. **Recommend (a).**
8. **The honest goal for year one.** At Rs 1 lakh, a good strategy might earn a few thousand rupees a year after costs and tax [A], and it might earn nothing. Do you agree the first goal is a proven, rule-following process, judged against simply holding a Nifty 50 index fund, and that "don't trade" is a valid result? (a) agree; (b) I want income targets. **Recommend (a).** No strategy here can promise income.

## Sources (accessed 2026-12-04; `index.md` R1-R16 also apply)
- [S-1] Zerodha GTT: https://support.zerodha.com/category/trading-and-markets/charts-and-orders/gtt/articles/what-is-the-good-till-triggered-gtt-feature ; https://support.zerodha.com/category/trading-and-markets/charts-and-orders/gtt/articles/why-can-t-i-see-my-gtt-order-after-it-was-triggered-but-not-executed-till-the-eod ; terms https://zerodha.com/tos/gtt (triggered GTT = same-day limit order, one trigger only; sell GTT on holdings needs eDIS/DDPI; read via search summary)
- [S-2] Kite Connect pricing: https://support.zerodha.com/category/trading-and-markets/general-kite/kite-api/articles/what-are-the-charges-for-kite-apis ; https://kite.trade/forum/discussion/15015/revising-kite-connect-fees-from-2000-to-500-per-month (Rs 500 a month incl. historical data; GST treatment unverified)
- [S-3] Momentum drawdown 2024-25 (secondary): https://www.wrightresearch.in/blog/momentum-strategies-underperforming-2025-data-insights/ (index about -31.8%, 27 Sep 2024 to 7 Apr 2025) ; https://arthgyaan.com/fund/motilal-oswal-nifty-200-momentum-30-index-fund-direct-growth/149800 (fund about -30%). Not an official NSE figure; verify on niftyindices.com data
- [S-4] STT on ETFs: https://support.zerodha.com/category/account-opening/resident-individual/ri-charges/articles/stt-etfs (0.001% sell side for delivery on "other ETFs"; not checked against the Finance Act)
- [S-5] Turn of month India: https://ideas.repec.org/a/rfb/journl/v15y2023i2p101-118.html (Nifty 50 and Sensex 2007-2023; abstract only; no cost test found) ; https://ideas.repec.org/a/sae/busper/v10y2022i1p9-26.html
- [S-6] NSE terms of use (no automated collection, scraping or harvesting): https://www.nseindia.com/static/nse-terms-of-use ; NSE data policy https://www.nseindia.com/static/market-data/nse-data-policy
- [S-7] SEBI PIT Reg 7(2) disclosures (Rs 10 lakh a quarter threshold; insider to company, company to exchanges): https://www.sebi.gov.in/sebi_data/meetingfiles/jan-2019/1547524503863_1.pdf ; https://vinodkothari.com/2020/09/sebi-automates-continual-disclosures-under-pit-regulations/ (the exact "two trading days" timings were not confirmed in these sources: verify in the current regulation text)
- [S-8] NSE price bands and surveillance: https://www.nseindia.com/static/products-services/equity-market-price-bands ; ASM FAQ https://nsearchives.nseindia.com//web/mediaattachment/2026-08/FAQs_-_Additional_Surveillance_Measure_ASM_20260812103311.pdf
- [S-9] SEBI LODR Reg 29 / 33 (secondary; sources conflict on 2 working days vs 5 days notice): https://ca2013.com/lodr-regulation-29/ ; https://www.nseindia.com/static/companies-listing/compliance-information-compliance-calendar-main-board ; Reg 33 45 days: https://www.sebi.gov.in/sebi_data/meetingfiles/oct-2024/1728300135040_1.pdf
- Tax figures (20% short-term, 12.5% long-term above Rs 1.25 lakh) as in `index.md` R12 (secondary sources); confirm with a CA.
