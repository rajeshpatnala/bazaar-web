# Backtesting and re-running analysis: plan (dev-backtest, 2026-12-04)

Status: design proposal for later planning. No code, config or spec changed. Nothing was run (no backtest, no tests).
Not investment advice; the app is not SEBI-registered; a backtest is evidence about the past, not a promise.
Marks: **[A-n]** = assumption or unproven number (section 12). **[Q-n]** = owner question (section 11).
Read from: `crates/backtest` (parts), `crates/{risk,scanner,store,cli}` (spot checks, checkout at `develop` 3340509), the F9 record and `docs/strategy/F9-backtest-policy.md`,
F8/F8b specs, `.agents/research/strategies/`, `.agents/plans/ROADMAP.md`, `config/{backtest,charges,data,strategies}.toml`.

## 0. In plain words
- The testing engine exists and is careful about cheating and costs. **You cannot yet run it on real history**: there is no command, no saved results and no report.
- Before it can ever say "this strategy has evidence", two things must be settled: how old trades are charged (section 2.1) and how the 30-trade rule works inside the test (section 2.2).
- Re-testing should be planned and recorded. Looking again and again until something passes is the main way a backtest misleads.

## 1. What exists today
| Area | What is built (F9, done; one acceptance item open) |
|---|---|
| Engine | One instrument and one strategy per run, NSE/BSE cash equity, daily bars; decide on bar `i` close, fill at `i+1` open |
| Costs | `CostModel` over `config/charges.toml`, including DP charge once per share per day; matched 5 owner calculator samples within Rs 0.05 per line (F9 record); no contract-note check |
| Slippage and fills | Per class from `config/backtest.toml`; gap through stop fills at the open; stop wins a same-bar tie; target needs a trade-through; 2x stress for a plain run |
| Discipline | The real DecisionGate over `risk.toml`, no override; sizing through `risk::size_with_cost` |
| No look-ahead | Strategy sees a `DataView` ending at the closed bar; `lookahead_` property tests |
| Walk-forward | Rolling 24 months in-sample (IS) / 6 out-of-sample (OOS) / step 6; warm-up 250 bars; at least 4 folds; 30 pooled OOS trades; fold vote; OOS/IS ratio; single-fold check; trial penalty |
| Provenance | Config hashes, charge `verified_on` range, data range, universe, parameter sets, trials, approximate-cost flag |
| Tests | Golden runs on a synthetic series (24 trades, pinned as low evidence) |

## 2. Gaps
| # | Gap | Why it matters |
|---|---|---|
| G1 | No `backtest` subcommand in `crates/cli` (the `just backtest strategy from to` recipe calls one) | The owner cannot run anything |
| G2 | No stored runs (no backtest migration) and no real `EvidenceSource` behind the scanner port | No result survives; no idea can show evidence |
| G3 | One instrument per run | 3-open-position, daily/weekly loss and sector limits across shares are not simulated; pooled results overstate capacity; momentum cannot be tested |
| G4 | Every charge rate set starts 2026-11-20; `history_policy = "strict"` | Strict runs refuse all earlier history (section 2.1) |
| G5 | G01 inside the walk-forward (section 2.2) | Likely zero OOS trades on real data |
| G6 | No as-of lot/tick lookup (TS-F9-2) | Today's tick would be applied to the past; must exist before any result is shown |
| G7 | 2x slippage stress is not part of the walk-forward verdict (the `Assessment` doc says "still to come"); no chained OOS drawdown | Two evidence-bar rows cannot be judged |
| G8 | I found no code for the +-20% parameter check or Monte Carlo; exercise STT, partial exits, delivery minimum not modelled | Bar rows missing; options must not be tested yet |
| G9 | `data.toml [history] daily_years = 3`; 4 folds need about 5 years [A-1] | Runs would end "low evidence" whatever the strategy |
| G10 | Candle store overwrites a bar on re-import (upsert); no data version | An old result cannot be reproduced after a correction |
| G11 | `[trials] prior_trials` is one hand-set number for all strategies; no trial ledger | Repeated trying can go uncounted |
| G12 | No index/ETF charges, event dates, historical index membership; corporate-action adjustment of the source is unverified | Blocks turn-of-month, results drift, insider follow, momentum |
| G13 | No post-tax view, no index-fund comparison | Owner cannot judge "was it worth it" |

### 2.1 Conflict: costs on old trades (decide first)
`ROADMAP.md` records O2 = B **confirmed**: today's rates on past trades, paper only, labelled approximate, live stays strict, "decision record needed"; pass/fail uses after-charge results.
F9 policy Q1 and `backtest.toml` say the opposite: approximate-cost runs are "exploratory" and **never** reach the evidence bar. I found no decision record in `docs/adr/`.
Proposed: a second, separate verdict, **"paper evidence (approximate costs)"**, that can satisfy G01 in paper mode only; the strict verdict stays as is and is the only one live mode accepts.
This loosens a rule, so it needs the written record, the owner, quant-reviewer and risk-guardian. The label must be a type the live path cannot accept, not a boolean someone can forget.
Extra guard [A-2]: such a run must also pass with charges and slippage stressed (2x slippage; higher charge stress as a report line).

### 2.2 Likely blocker: the 30-trade rule inside the walk-forward (read in code, not run)
`walk_forward` runs one bar series. Each OOS window is gated with the **IS window's** figures as G01 evidence, and G01 needs 30 trades. A daily swing strategy on one share will rarely make 30 trades in 24 months [A-3].
If so, every OOS entry is refused and the result is permanently "low evidence".
Proposed fix (needs quant-reviewer and risk-guardian ruling before build): run walk-forward over the whole universe and give G01 the **pooled** IS figures; if that is still short, treat G01 in OOS measurement like IS (G01 not applied to the measurement, every other rule applied) and judge the 30-trade bar once, on pooled OOS trades. Never lower 30.
First task of the build: a fixture test that shows the behaviour.

## 3. Rules every test follows
| Topic | Rule |
|---|---|
| Data | Official sources only (Kite history or NSE archives), owner-run import. Daily, closed bars, corporate-action adjusted; unadjusted instrument = no signals. Gaps are reported, never filled |
| History length | At least 6 years daily (ROADMAP O6) [Q-2] |
| Universe | Fixed and written down **before** the run, with source and date. Today's Nifty list on past years favours survivors: label the result "survivorship UNVERIFIED" until historical membership exists |
| Costs | Only `config/charges.toml`; a missing rate is a failed run. Report gross, charges by line, net. ETF and index rates must be added with `source` and `verified_on` first |
| Slippage | `config/backtest.toml` per class; verdict also at 2x. Later: compare with measured paper slippage |
| Sizing and limits | Same sizing and DecisionGate as paper and live, from `risk.toml`; refusals counted by rule id and shown |
| No look-ahead | Closed bar only; universe, liquidity floor, ranks and regime computed as of that bar; events by **publication time**; lot/tick as of the trade date; a back-adjustment must not leak a later action into price floors or sizing; each new data source gets its own `lookahead_` test (change the future, past results unchanged) |
| Warm-up | 250 bars excluded; no position carried from IS into OOS |
| Trials | Every distinct parameter set, universe variant or rule variant looked at counts. The penalty in `backtest.toml` raises the bar. Counted per strategy in a ledger that only grows |
| Sealed holdout (new) | Keep the most recent 12 months unopened until a strategy passes everything else; open once [A-4] [Q-8] |
| Honest limit | The default parameters were chosen by people who know the past. The only untouched test is forward paper trading |

## 4. Pass / fail gates
All on pooled OOS trades, after charges and slippage. Existing values come from `config/backtest.toml` and `risk.toml [gate.evidence]`; "new" values are proposals.

| # | Gate | Value | Today | On fail |
|---|---|---|---|---|
| E0 | Run is valid: data complete, rates and lot/tick found, look-ahead suite green, clean commit | all | partly | no result |
| E1 | Folds | >= 4 | built | Low evidence |
| E2 | Pooled OOS trades | >= 30 (Provisional); >= 100 and 2 regimes with >= 10 each (Trusted) | built | Low evidence |
| E3 | Profit factor | >= 1.3 plus trial penalty (+0.1 / +0.2 / +0.3) | built | fail |
| E4 | Expectancy | >= 0.1 R | built | fail |
| E5 | OOS/IS ratio | >= 0.5 | built | fail |
| E6 | Profitable non-thin folds; more than one | >= 60%; thin = under 5 trades | built | fail |
| E7 | 2x slippage | expectancy stays above 0 | plain run only | fail |
| E8 | +-20% on each tuned parameter | profit factor stays > 1.1 (F8) | not found | report first; blocking later [Q-9] |
| E9 | Max drawdown | <= 10% of capital | per run; reported, not blocking until Monte Carlo (policy) | warning |
| E10 | Breadth: several shares and sectors; no single share or trade supplies the profit | share of profit from the largest [A-5] | new | warning |
| E11 | Against holding a Nifty 50 index fund, same window, after costs (estimated tax shown) | beats it, or says so plainly | new | warning [Q-7] |
| E12 | Sealed holdout | expectancy above 0, no breach of E9 [A-4] | new | do not promote |

Verdict words: **Failed**, **Low evidence** (not enough data, not the same as failed), **Provisional**, **Trusted**; each also marked **strict** or **approximate costs, paper only**.
A fail is a result and is stored. Nothing is tuned until it passes; a changed strategy is a new version and a new trial.

## 5. How each shortlisted strategy is tested
Common: sections 3 and 4. "Ready" = what must exist first.

| Strategy | Run design | Data | Costs and slippage notes | Extra checks and kill criteria | Ready after | Size |
|---|---|---|---|---|---|---|
| 1. Momentum rank (`momentum_rank`, F8b) | Monthly signal at month-end close, fill next open; portfolio run, 3 positions; tune only lookback and `top_pct` (every pair is a trial) | Adjusted daily bars, wide liquid universe, historical membership | Delivery; about 6-12 round trips a year per slot | Crash months reported separately; ranks as of that day only; compare with the index and a momentum index (context); 100 trades will take a wide universe | portfolio runner, rank context | L |
| 2a. `donchian_breakout` (F8, built) | Daily, frozen F8 params, trials = 1; pooled over universe | Adjusted daily bars | Delivery; about Rs 71 charges on a Rs 25,000 round trip (research note) | Results by regime; range-market losses shown; gaps through stops listed | phases P0-P4 | S once runner exists |
| 2b. `trend_pullback` (F8, built) | Same | Same | Same | Count overlap with 2a; if over 70% overlap and no added expectancy keep one [A-6] | same | S |
| (F8 `bollinger_reversion`, built, not shortlisted) | Same; run because it exists | Same | Small targets: costs likely decide | Fail early if net expectancy is below 0 before stress | same | S |
| 3. Turn-of-month index | Entry N sessions before month-end, exit session M; **fix one N/M before looking**; sessions from the calendar | Nifty 50 price and total-return closes, ETF history, 10+ years if available | ETF charges not in `charges.toml` (look up and cite first); DP per sell | About 12 trades a year, so 4 folds of 6 months are thin: needs long history and may stay Low evidence [A-7]; compare with all other days; testing N 2-4 x M 2-4 = 9 trials (penalty +0.1) | calendar strategy, ETF instrument and charges | M |
| 4. Results drift (`results_drift`) | Signal only after the results announcement was public (time-stamped); frozen params | Adjusted bars plus official results dates with release time | Wide stop, small size | Late or revised announcement test; results-day gap handling; G07 stays on | event feed | M plus feed |
| 5. Insider buy follow | Enter first close after the filing is public; size threshold fixed in advance | Official insider filings with filing time, since 2015 | Liquidity floor from F11 | Count qualifying events first; stop if too few for 30 OOS trades; filing date, never trade date | feed and a written spec | M plus feed |

Order: 2a, 2b (and bollinger) -> 3 -> 1 -> 4 -> 5. The research note ranks momentum first on evidence; it is tested third only because it needs the most new building.

## 6. When analysis is re-run
Two different things: **checking** (cheap, frequent, changes nothing) and **re-testing** (a new recorded run that may change a verdict).

### 6.1 Calendar
| When | What runs | May change a verdict? |
|---|---|---|
| Daily (evening) | Data freshness; is each stored verdict still current (hashes match); today's ideas show its label and age. No backtest | Only to "stale" |
| Weekly | Paper trades vs model: slippage, charges, refusals; data corrections received | No |
| Monthly | Decay watch (daily-strategist 6.2); "shadow replay" of the month with frozen params next to paper trades | Proposes Watch or Suspend |
| Quarterly | Full re-test of every non-retired strategy, frozen params, newest data | Yes |
| Yearly or on request | Review of universe, assumptions, rates; replay a few old runs to prove they still reproduce | Yes |

Verdict maximum age: 100 days, then stale [A-8]. Re-tests on newly added months are not fresh out-of-sample proof for a changed strategy.

### 6.2 Triggers
| Trigger | Detected by | Effect | Action |
|---|---|---|---|
| New bars only | later date | verdict stays | next scheduled run |
| Past bar corrected, gap filled | data hash differs for the run's range | affected verdicts **stale** now | re-test; show old vs new |
| Split, bonus, dividend adjustment | adjusted history changed | stale | re-test that universe |
| `charges.toml` change, or older than `max_age_days` (90) | file hash, date | stale (new rates); warning (age) | owner re-verifies; re-test |
| `risk.toml` change that affects entries or size | hash | stale | re-test; tightening too |
| `backtest.toml` change | hash | stale | re-judge by re-running, never by editing the old verdict |
| Strategy params, rules, universe | strategy version / params hash | **no evidence** for the new version | new run, trial count +1 |
| Regime definitions (`[regime]`) | hash | stale | re-test |
| Engine, cost, fill, sizing or gate code | golden results differ, or declared "engine semantics version" bumps | stale when results can differ | developer states why in the PR |
| Calendar, lot or tick change affecting the range | snapshot hash | stale | re-test |
| Bug found in a past run | bug record | mark **invalid** (kept, never deleted) | fix, re-run, explain the difference |
| Paper slippage > 2x model; strategy drawdown > 1.5x its test; expectancy of last 30 trades below 0 | monthly watch [A-9] | Watch / Suspend proposal | re-test with measured slippage (tighten only without owner) |

Stale or invalid verdicts give G01 **no evidence** (ideas blocked or exploratory per mode). Open positions and their stops are never touched.
A re-test that fails moves the strategy to Retired (daily-strategist 6.2); a revival is a new version.

## 7. Run records: reproduce and compare
Stored append-only, all-or-nothing. A half-written run is not visible.

| Group | Fields |
|---|---|
| Identity | `run_id`; kind (plain, walk-forward, stress, holdout, replay); IST start; why it ran (trigger); who ran it; replaces / compares with |
| Code | git commit, dirty flag (a dirty tree cannot produce a verdict), engine semantics version |
| Config | content hashes **and a saved copy** of `backtest`, `charges`, `risk`, `strategies`, calendar and events files |
| Data | universe list with source date; per instrument: source, adjusted flag, first and last bar, row count, content hash; **a frozen copy of the bars used** (Parquet in the data folder) because the store overwrites corrected bars; instrument snapshot ids; known gaps |
| Strategy | id, version, parameters, params hash, trial number from the ledger |
| Results | every trade (gross, each charge line, slippage, net, R, regime), refusals by rule id, equity curve, folds, pooled metrics, each gate E0-E12 with value and limit, verdict, cost basis, label |

- Input fingerprint = hash of code, config, data and strategy fields. Same fingerprint must give identical results (determinism check; a mismatch is a bug).
- Compare two runs: first list which inputs differ, then which trades appeared, vanished or changed, then each gate old -> new.
- Trial ledger per strategy: one row per set ever evaluated, including failed and abandoned runs; never reset.
- Evidence served to the scanner must match the current strategy version, params hash and config hashes, and only count trades closed before the decision bar. Anything else = none.
- Daily advice records (daily-strategist 6.3) point to the `run_id` of the evidence they showed.

## 8. What the owner sees (plain words)
**Result page for one run** (numbers below are an invented example of layout only):
> **donchian_breakout: not enough evidence yet** (approximate costs, paper only)
> Tested: 50 shares, Jan 2021 to Nov 2026, on data as of {date}.
> If you had followed it: before charges Rs +X, charges Rs Y, slippage Rs Z, **after all costs Rs N**.
> 22 test trades (30 needed). Won 9, lost 13. Typical loss Rs A; worst losing run B trades; deepest fall Rs C (D% of Rs 1,00,000).
> With worse prices (double slippage): Rs M.
> Just holding a Nifty 50 index fund over the same time: Rs K.
> Why not passed: too few trades.
> What can make this wrong: today's charge rates used for old years; only shares that survived; past results are not a promise.

Always first: rupees at risk and money after costs. Always visible: trade count, test period, cost basis, trials tried, data warnings, disclaimer. Never: "safe", "sure", "accurate", a chance of winning.

| Report | When | Contents |
|---|---|---|
| Run result | after each run | as above, plus gate table (pass/fail with value and needed value) |
| What changed | after a re-test | old vs new verdict and the input that caused it |
| Strategy health | monthly | one line each: green / watch / suspended; evidence age; paper vs test |
| Needs your action | whenever true | "Evidence out of date: charges changed on {date}. Run: `just backtest ...`" |

## 9. Build slices (sizes are estimates of changed lines incl. tests; PRs under 500)
Builds on ROADMAP slices 13-17 (all "not started" in its table).

| Phase | Slice | Content | Size | Depends on |
|---|---|---|---|---|
| P0 | decisions | 2.1 record, 2.2 ruling, pooled vs per-share evidence (ROADMAP recommends pooled) | no code | owner, quant, risk-guardian |
| P1 | prove G5 | fixture test of the walk-forward G01 behaviour, then the agreed fix | ~300 | P0 |
| P2 | pooled universe runner | many shares, pooled folds and trades | ~400 | P1 |
| P2b | portfolio limits | one shared ledger and clock: 3 positions, daily/weekly loss, sector across shares; deterministic order | 2 PRs ~800 | P2 |
| P3 | ROADMAP 13 | as-of lot/tick; approximate-cost rule from P0 | ~350 | P0 |
| P4 | data manifest | content hashes, frozen bar copy, gap list | ~350 | F12/F3 |
| P5 | ROADMAP 14 (+ ledger) | stored runs, trial ledger, append-only | 1-2 PRs ~500 | P4 |
| P6 | ROADMAP 15 | owner-only `backtest` command (fixtures in tests); pinned golden run through the real gate | ~380 | P2, P3, P5 |
| P7 | ROADMAP 16 | verdict with E7, E10, E11, chained drawdown; plain-word report | 2 PRs ~600 | P6 |
| P8 | ROADMAP 17 | evidence adapter; stale/invalid = none; paper-only label as a type | ~300 | P7, P9a |
| P9a | staleness | trigger table 6.2, "needs your action" | ~350 | P5 |
| P9b | replay and compare | reproduce by `run_id`, diff report | ~350 | P5 |
| P10 | robustness | +-20% check, Monte Carlo, sealed holdout | 2 PRs ~700 | P7 |
| P11 | monthly watch | decay triggers, shadow replay | ~400 | P8, paper trades |
| P12 | turn-of-month | calendar strategy, ETF instrument and charges | ~500 | P7 |
| P13 | momentum | rank context, monthly rebalance | L ~1,200 | P2b, membership data |
| P14 | event strategies | results dates, insider filings (feeds are data work) | M each + feeds | P7 |

Rough total for P1-P9b: about 4,700 lines in about 13 PRs (estimate). First useful owner result: after P7. Until P2b, every report must say "limits across shares not simulated".
Reviews: quant-reviewer on all; risk-guardian on P1, P2b, P8 (risk, evidence gate). Each slice needs its own failure modes at planning; the main ones: look-ahead, today's rate/lot applied to the past, half-saved run, stale or approximate evidence served as strict, trials not counted, tests reading `data/`.

## 10. The owner's own steps
1. Answer section 11.
2. Create the Kite app and confirm historical-data access (ROADMAP O1); run `just set-secret` only after its slice merges.
3. Confirm the share list with source and date (O5) and the history length (O6).
4. Re-check `config/charges.toml` against the broker page (and one real contract note when you have one); note the date.
5. If strict evidence is wanted: collect dated official circulars for older rates.
6. Import data and run the tests yourself (`just import-bhavcopy`, the Kite history command once built, `just backtest <strategy> <from> <to>`). Agents never run these.
7. Read the report; note any variant you tried outside the app so the trial count is honest.
8. Quarterly (and when the app says "needs your action"): refresh data, re-run.
9. Never relax a limit or a gate to make a strategy pass; any loosening is a written decision.

## 11. Questions for the owner (recommendation in bold)
1. **Old trades, today's charges: may that count?** You earlier agreed (paper only). (a) yes, as "approximate, paper only", written down; live stays strict; (b) no, find old official rates first; (c) both: (a) now, (b) before any live money. **Recommend (c)**.
2. **How much price history?** (a) 3 years (too little to judge); (b) 6 years; (c) 10 years where available. **Recommend (b)**, (c) for the index test.
3. **Which shares?** (a) Nifty 50; (b) Nifty 50 plus Next 50; (c) your own short list. **Recommend (a) to start**, then (b); (c) makes results easy to fool.
4. **Judge a strategy across all shares or share by share?** (a) all together; (b) each share. **Recommend (a)**, with a "few trades on this share" note.
5. **Who starts re-tests?** (a) you, quarterly and when the app asks; (b) automatic. **Recommend (a)** (the command is owner-only today).
6. **If a re-test fails?** (a) stop new ideas from it automatically and tell you; (b) only warn. **Recommend (a)**; it never sells anything.
7. **If a strategy passes but earns less than an index fund?** (a) fail it; (b) show it clearly and put it on watch; (c) ignore. **Recommend (b)**.
8. **Keep the latest 12 months sealed for one final exam?** (a) yes; (b) no. **Recommend (a)**.
9. **Should the "small change in settings" and bad-luck simulations be able to fail a strategy?** (a) warn only until built and reviewed, then block; (b) always warn only. **Recommend (a)**.
10. **Tax in reports?** (a) show an estimate beside the result; (b) also use it in pass/fail; (c) leave out. **Recommend (a)**; ask a CA about your own case.

## 12. Assumptions and unproven numbers
- A-1: 4 folds need about 5 years (250 warm-up bars, about 1 year, plus 24 + 4 x 6 months); about 250 sessions a year.
- A-2: the approximate-cost stress and its size.
- A-3: per-share swing trade counts are below 30 in 24 months (not measured).
- A-4: 12-month sealed holdout and its pass rule.
- A-5: concentration limit, value to be set. A-6: 70% overlap (from the F8b note on a related pair; applying it here is my proposal).
- A-7: trade counts for turn-of-month. A-8: 100-day verdict age. A-9: watch thresholds (daily-strategist A-7).
- All `backtest.toml`, slippage and strategy parameter values are owner-policy conventions marked unverified.
- Research-note figures (charges per round trip, tax rates, published study results) were not re-checked here.
- Line and PR sizes are estimates; ROADMAP notes earlier line estimates ran low.
- Whether Kite history is corporate-action adjusted, and what official event feeds allow, must be verified before use.
