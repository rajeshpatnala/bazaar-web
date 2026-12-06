# Daily strategist: design for everyday use in the app (market-strategist, 2026-12-04)

Status: **design proposal for later planning** (owner request 2026-12-04). No code, config or spec changed. Not investment advice; the app is not SEBI-registered; no idea is certain.
Inputs: `index.md` (strategy research), `docs/strategy/F6-F11*.md`, `config/risk.toml`, `config/strategies.toml`, handbooks `bz-market-strategy`, `bz-trading-discipline`.
Notation: **[A-n]** = an assumption or unproven number to be tested or confirmed (list in section 10). **[Q-n]** = owner question (section 12). Config keys are written `file: section.key`.

## 0. What the "daily strategist" is
A fixed, rule-based daily routine inside the app that: (1) judges the market from closed daily bars, (2) turns on, reduces or switches off strategies, (3) proposes at most a few sized, explained ideas (or "no trade today"), (4) reviews every open position each evening and proposes hold / exit / raise-stop, (5) sends every order through the DecisionGate and the owner's approval, (6) keeps an evidence record per strategy so weak ones are watched and retired, and (7) stores a run record so any day's advice can be replayed exactly.
**AI model at run time: not needed and not recommended.** Every step is deterministic rules over stored data, so the same inputs always give the same output and can be tested and replayed. An AI model would make advice non-reproducible and harder to audit. Whether to allow one anywhere (for example only to help write the owner's journal notes, never to choose trades) is the owner's decision [Q-5].
It is a *daily-bar, swing and positional* strategist. It does not make intraday decisions, does not trade F&O (later phase, `index.md` section 7) and never places an order on its own.

## 1. Daily routine: what runs, what the owner sees, what the owner decides
Times come from the market calendar config (sessions, holidays); none are hardcoded. On a non-trading day only the weekly/monthly jobs run.

| Step | When | What the strategist does | What the owner sees | Owner decides |
|---|---|---|---|---|
| 1. Data check | After the close, once end-of-day data is available | Loads closed daily bars, index closes, instrument master, ban list, event dates; checks freshness (section 7) | "Data status: complete / missing X (as of {date})" | Nothing, unless data is missing: run the owner-only import, or accept "no new ideas today" |
| 2. Market check | Evening run | Market regime from Nifty 50 closed bars (F7) -> **market mode** (section 2) | One line: "Market: Uptrend, normal swings. Mode: Normal. 3 strategies on." | Nothing |
| 3. Position review | Evening run | Each open position through the review rules (section 4) | Per position: Hold / Exit at next open / Stop raised to X, with rupees at risk now | Approve or reject each proposed exit or stop change (exits are never blocked by entry limits) |
| 4. Ideas scan | Evening run | Enabled strategies over the universe, regime fit, events, gate pre-check, sizing, ranking (section 3) | "Ideas to consider tomorrow": at most `strategies.toml: scanner.max_results` (5), each with rupee risk first; a separate "blocked" list with reasons; or the No-trade panel | Which ideas to queue for tomorrow (queueing is not an order) |
| 5. Run record | End of evening run | Saves the run record (section 6.3) | "Run saved: {run_id}" | Nothing |
| 6. Before open | Before the session | Re-checks ban list, event dates, kill switch, daily/weekly lockouts; cancels queued ideas that are now blocked | Queued ideas still valid / cancelled with reason | Nothing new is proposed before the open |
| 7. Entry window | Session, entry window from config [A-1, Q-1] | For each queued idea: live quote fresh (`risk.toml: hard_limits.max_quote_age_secs`), price inside the entry zone (G10, tolerance 0), then a gate decision | Order ticket: shares, entry zone, stop, rupee risk incl. charges, gate result | **Approve or skip** within `execution.approval_ttl_secs` (300 s); a quote drift beyond `execution.max_quote_drift_bps` (50) cancels |
| 8. During the day | Session | Watches only: stop hits (paper engine or broker stop), lockouts, kill switch, stale quotes. **No new ideas intraday.** | Alerts: "Stop hit on X: loss Rs Y. Daily loss so far Rs Z of Rs 3,000." | Nothing; may press the kill switch any time |
| 9. After close | Evening run (steps 1-5 again) | Marks positions to the close; journal entries created for every closed trade | Day summary: P&L in rupees, risk used, rules that fired | Write the journal note (why taken, what was felt, rule followed?) |
| 10. Weekly review | First non-trading day of the week | Week report (section 6.4) | Rupee P&L, trades vs plan, rule breaks, each strategy's health light | Confirm the week's lessons; nothing about rules changes here |
| 11. Monthly review | After the last session of the month | Monthly strategies rebalance (momentum, turn-of-month exit/entry) and strategy health review | Rebalance proposals; health table with Watch/Suspend proposals | Approve rebalance orders; approve a suspension (a suspension may be applied automatically if the owner chooses [Q-8]) |
| 12. Quarterly | After the quarter's last session | Re-runs F9 evidence on the newest data with frozen parameters; readiness report | Evidence labels per strategy; readiness bar status | Promotions, retirements, any change of parameters (new version) |

Rule: the main decisions happen **in the evening on closed bars**; the morning only executes or cancels what was planned. "Plan the trade in the evening, trade the plan in the morning."

## 2. Market condition and which strategies are on
Judged once per evening from **closed daily bars only**, by F7 (`docs/strategy/F7-regime-definitions.md`): trend (Up/Range/Down/Mixed/Unknown), volatility (Low/Normal/High/Unknown) and the Breakdown flag, each with an `as_of` date. India VIX and breadth are optional inputs; when missing the label says so and nothing is guessed.

### 2.1 Market mode (new summary layer over F7, proposal)
| Mode | Market regime (Nifty 50) | Meaning for the owner | New entries |
|---|---|---|---|
| **Normal** | Up x Low or Normal | Conditions suit our main ideas | Up to the gate limits (G18: 3 a day) |
| **Careful** | Up x High, or Range x Low/Normal | Ideas exist but fail more often | **Reduced**: max 1 new entry a day, risk per trade halved to 0.5% (Rs 500) [A-2, Q-4] |
| **Stand aside** | Down (any vol), Range x High, Mixed | Odds are against new long trades | **None**; open positions are still reviewed |
| **Stress** | Breakdown flag true | Market under stress | **None**; open positions get the stress rule in 4.2 |
| **No data** | Unknown, or data stale (section 7) | We cannot judge | **None**; reason shown |
Reduced mode is a tightening only (smaller than today's limits), so it does not relax any rule; it still needs new config keys and the owner's yes.

### 2.2 Strategy switchboard (stock regime still has to fit per strategy, F8/F8b)
| Strategy (status) | Normal | Careful | Stand aside / Stress / No data |
|---|---|---|---|
| `donchian_breakout` (F8, built, disabled) | On | Reduced (Up x High only with F11 penalty) | Off |
| `trend_pullback` (F8, built, disabled) | On | Off in Up x High; Reduced in Range market only if stock is Up | Off |
| `bollinger_reversion` (F8, built, disabled) | On only when the **stock** is Range x Low/Normal | Reduced | Off |
| `momentum_rank` (F8b, not built; monthly) | On at month-end | Reduced (fewer new names) | No new names; holdings keep their stops |
| `turn_of_month_index` (new, research) | On if it ever passes evidence | On (index trade, small) [A-3] | Off |
| `results_drift`, `insider_buy_follow` (research) | On | Reduced | Off |
A strategy is only in the table's "On" column if its config says `enabled = true` **and** its evidence label allows it (section 6). Today all are disabled and "Low evidence", so the app may show ideas only as paper ideas tagged `exploratory` (G01).

### 2.3 No trade today (a normal, frequent outcome)
Shown when: mode is Stand aside/Stress/No data; or no idea passes all rules; or a lockout is active (G03 daily, G19 weekly, G08 cool-off, kill switch). Wording (template; facts filled from the run record):
> **No trade today.** Nothing met our rules, so no money is put at risk. Your paper balance stays at Rs {equity}.
> Why: {market_label} (as of {as_of}). {n_scanned} stocks checked: {n_regime} blocked by market or stock conditions, {n_events} near results or other events, {n_data} had missing data, {n_gate} stopped by your risk limits.
> What would change this: {change_condition, e.g. "Nifty closing back above its 50-day average for {confirm_bars} days"}.
> Waiting is a position too.

## 3. Selecting and ranking ideas
### 3.1 Pipeline (each step logs its count for the No-trade panel; all deterministic)
1. Universe: instrument master, NSE equity cash, liquidity floor `scanner` median 20-day traded value (F11: Rs 10 crore), not on the ban list, not circuit-locked, adjusted candles only.
2. Signals: each enabled strategy's `on_bar` on the closed bar (no look-ahead), at most one signal per instrument per strategy.
3. Regime fit: `RegimeFit::allows(market, stock)` plus the market mode (section 2).
4. Events: results/board-meeting/policy dates inside the planned hold window -> blocked (G07) or warned per strategy [Q-2].
5. Sizing: shares = floor(min(risk budget / (entry_high - stop), `max_position_value_pct` cap, `max_notional_per_order_inr` cap)); risk budget = 1% (or reduced mode) minus the charges buffer. If shares < 1, drop ("too expensive for your limits").
6. Gate pre-check: the same DecisionGate rules the order will face (G01-G19); a failure moves the idea to the **Blocked** list with the rule id and plain reason. The pre-check never replaces the real gate at order time.
7. Score and rank (F11): confidence capped by evidence (`low_evidence_cap` 55) before ranking; family counted once (two trend ideas on one stock = one idea); ties within 3 points shown as "similar".
8. Portfolio fit: drop ideas that would breach open-risk (G04b), sector (G05) or correlation limits with what is already held; show the remaining **top `max_results` (5)**. Never fill the list for the sake of it.

### 3.2 Required fields per idea (F8 section 7, plus the additions marked +)
Rupee risk incl. charges (first), entry zone (low, high, valid until), stop, target(s) or exit rule, horizon / time stop, shares and position value, reward:risk at the worst fill, market and stock regime with the fit sentence, strategy id **+ version + params_hash**, facts list, evidence label with trade count and `costs_applied`, event warning, "proven wrong if" line, **+ data as_of date**, **+ run_id**, **+ what limit decided the size** (risk, 25% cap or order cap), disclaimer constant.

### 3.3 Why panel wording (order: risk, setup, market, wrong-if, exit, evidence, caution)
> **Risk first:** if this goes wrong you could lose about **Rs {risk_rupees}** (including about Rs {charges} charges). That is {risk_pct}% of your Rs {equity}.
> **Setup:** {strategy_sentence, from the strategy spec}.
> **Market today:** {market_label}; this idea {fits / fits less well} in it.
> **Proven wrong if:** price falls to or below Rs {stop}. The stop is set at entry and is never moved down.
> **Exit plan:** {exit_rule_text}; at the latest after {time_stop} trading days.
> **Evidence:** {evidence_label} ({n_trades} past trades, costs {included/not included}). Past results are not a promise.
> **Watch out:** {top weakness from the spec}. Size was limited by {sizing_limit}.
Forbidden words (wording rules): buy now, you should, tip, sure, safe, guaranteed, accurate. Score is called "score", never "chance".

## 4. Life of a position
States: `Queued` -> `Approved` -> `Open` -> (`ExitProposed` -> `ExitApproved`) -> `Closed` -> `Journaled`. A queued idea expires at the end of its entry zone validity.

### 4.1 Evening review, applied to every open position in this order (first match wins)
| # | Check (closed bar) | Proposal | Rule |
|---|---|---|---|
| 1 | Stop was hit during the day | Already closed; record fill and slippage | Stop is a standing order from entry [A-4] |
| 2 | Strategy exit rule true (e.g. close below exit channel, below EMA50) | **Exit at next open** | From the strategy's `manage` hook, F8 |
| 3 | Time stop reached | **Exit at next open** | `max_hold_bars` per strategy |
| 4 | Results/board meeting before the next review | **Exit before it** (default proposal) or Hold with warning | [Q-2]; a results gap can exceed the Rs 1,000 plan |
| 5 | Market mode = Stress | Raise stop to the higher of current stop and break-even if open profit >= 1R; otherwise Hold | [A-5] tightening only |
| 6 | Stock regime turned Down (confirmed) | Exit at next open for reversion strategies; trend strategies keep their own exit rule | F8 `bollinger_reversion` already has this |
| 7 | Trailing rule says raise stop | **Raise stop to X** (`TightenStop`, upward only, G09) | Per strategy |
| 8 | None of the above | **Hold** | Wording: "Hold. Nothing changed. Stop Rs {stop}; at risk now Rs {open_risk} (open profit Rs {pnl})." |

- **Sell part:** not in v1 (whole-position exits keep the record simple). Later option.
- **Add:** averaging down is refused by the gate (G11, hard). Adding to a winner is **off** (F8 reject list: no pyramiding) [Q-3]. A second signal on a held stock is ignored and logged.
- Exits and stop raises also go through approval, but entry limits (G18, lockouts) never block an exit; kill switch allows reduce-only (`execution.kill_allow_reduce_only`).
- After any losing exit: re-entry lockout in that stock (G17, `hard_limits.min_reentry_lockout_minutes` 60) and cool-off after consecutive losses (G08).

## 5. Risk and discipline: what the gate enforces (the strategist never bypasses it)
Every entry, exit and stop change is a proposal -> DecisionGate -> owner approval -> paper executor (live only after the readiness bar and the owner's opt-in). The strategist's own checks only *pre-filter*; the gate decides.
| Rule | Key (config/risk.toml) | Value today |
|---|---|---|
| Evidence before approval (G01) | `hard_limits.min_oos_trades` | 30; below it paper-only `exploratory` |
| Risk per trade (G02) | `limits.max_risk_per_trade_pct` | 1% = Rs 1,000 |
| Daily loss lockout (G03) | `limits.max_daily_loss_pct`, `on_daily_loss` | 3% = Rs 3,000, lock new entries |
| Open positions / total open risk (G04a/b) | `limits.max_open_positions`, `max_total_open_risk_pct` | 3 / 3% |
| Sector, correlation (G05) | `hard_limits.max_sector_pct`, correlation keys | 30% (unverified) |
| Ban list age, events, expiry day (G06/G07) | `max_ban_list_age_hours`, event calendar | 24 h |
| Cool-off after losses (G08) | `hard_limits.max_cooloff_after_losses` | 2 |
| No stop widening, no averaging down (G09/G11) | behaviour keys | refused |
| Entry zone tolerance (G10) | `max_entry_zone_tolerance_bps` | 0 |
| Position value (G14) | `limits.max_position_value_pct` | 25% = Rs 25,000 |
| Quote age (G15) | `max_quote_age_secs` | 5 s |
| Order caps (G16) | `max_orders_per_minute`, `max_orders_per_day`, `max_notional_per_order_inr` | 4 / 12 / Rs 25,000 (unverified) |
| Re-entry lockout, new entries per day (G17/G18) | `min_reentry_lockout_minutes`, `max_new_entries_per_day` | 60 min / 3 |
| Weekly loss (G19) | `limits.max_weekly_loss_pct` | 6% = Rs 6,000 |
| Overrides | `max_override_per_day/week`, `max_size_factor`, `min_confirm_delay_secs` | 1 / 3 / 0.5 / 10 s |
| Approval expiry, quote drift | `execution.approval_ttl_secs`, `max_quote_drift_bps` | 300 s / 50 bps |
Proposed new tightening rules (need owner yes and risk-guardian review): reduced mode (2.1) [Q-4]; **drawdown ladder**: equity 10% below starting cash -> new entries paused and a review required [A-6, Q-7].

## 6. How a strategy earns its place, is watched and is retired
### 6.1 Lifecycle (stored per strategy version)
`Idea` -> `Specified` (docs/strategy spec, trial count 0) -> `Backtested` (F9, net of costs; trials recorded) -> `Paper` (Low evidence, exploratory) -> `Provisional` (>= 30 OOS trades, every evidence-bar row passes) -> `Trusted` (>= 100 trades across regimes) ; any state -> `Watch` -> `Suspended` -> `Retired`. `Rejected` never reaches the scanner.
Evidence bar = `bz-market-strategy` section 5 (PF >= 1.3, expectancy > 0 after costs, walk-forward OOS/IS >= 0.5, +-20% parameter plateau, max DD <= 10%, breadth, trial honesty). Paper-to-live = `bz-trading-discipline` readiness bar (40+ days, 50+ closed paper trades, etc.), computed by code, never self-declared.

### 6.2 Decay watch (checked monthly; every number is [A-7], to be set from each strategy's own backtest)
| Trigger | Action proposed |
|---|---|
| Rolling last-30-trade expectancy after costs < 0 | Watch (Why panel shows "under watch") |
| Drawdown of this strategy > 1.5x its backtest max drawdown | Suspend new entries |
| Losing streak longer than the backtest Monte Carlo 99th percentile | Suspend new entries |
| Paper/live average slippage > 2x the F9 model | Watch; re-run F9 with measured slippage |
| Regime mix changed (strategy's fit cells absent for 3+ months) | No action (no signals is correct), note in monthly review |
| Re-test with frozen params fails the evidence bar | Retire (a new version must start again from Specified) |
Suspend/retire never touches open positions' stops; they run to their own exit.

### 6.3 Versioning and replay
- Strategy version = id + semantic version + `params_hash`; any parameter change = new version and trial count + 1; no parameter edits mid-month.
- **Run record** (per evening run): run_id, IST as-of date, git commit, hashes of `strategies.toml`, `risk.toml`, `charges.toml`, regime params, data snapshot id (candle store version per instrument up to the as-of bar), universe list, every signal, every block with rule id, ranked output, Why texts.
- Acceptance: `replay(run_id)` reproduces the same ideas, sizes and Why texts byte for byte; a test changes one later bar and shows earlier runs unchanged (no look-ahead).

### 6.4 Weekly and monthly report content
Rupee P&L (realised, open), R per trade, rules fired by id, overrides used, journal completion, per-strategy health light (green = within backtest bands, amber = Watch, red = Suspended), paper vs backtest comparison, comparison with holding a Nifty 50 index fund over the same period (`index.md` row 17).

## 7. Daily data (legal sources only) and what happens when it is missing
| Data | Source (official only; owner-run imports are HUMAN-ONLY recipes) | Freshness rule | If missing or stale |
|---|---|---|---|
| Daily OHLCV, adjusted | Kite historical API (read-only) or NSE bhavcopy archive (F3) | Bar for the last session in the calendar | No new ideas; positions reviewed on the last good bar with a warning; never a guessed bar |
| Nifty 50 index closes | Kite / NSE index archives | Same | Market mode = No data |
| Instrument master (lots, ticks) | Kite instruments (F2/F3) | Daily | Fail closed for affected instruments |
| Corporate actions | NSE corporate filings | Before adjusting | Instrument treated as unadjusted: no signals (F8 rule) |
| F&O ban list | NSE archive | `max_ban_list_age_hours` 24 | Fail closed (F11) |
| Results/board meeting dates | NSE/BSE corporate announcements (new feed) | Daily | Warning "results dates not checked" (F11 E1); owner decides block vs warn [Q-2] |
| Insider (PIT) disclosures | NSE/BSE disclosures (new feed, only for `insider_buy_follow`) | Daily | That strategy off |
| India VIX, breadth | Kite/NSE; breadth derived from bhavcopy | Daily | Optional; label says "not available" |
| Live quote at approval | Kite REST quotes | `max_quote_age_secs` 5 | Order refused (G15) |
| Charges | `config/charges.toml` (verified_on) | Re-verify when the owner updates | Old verified_on shown in the Why |
Never: scraping, TradingView extraction, paid-wall workarounds, filling gaps by interpolation.

## 8. What exists versus the gaps, and a phased build order (rough sizes; for the tech lead to plan)
Exists or in progress (codemap 2026-12-04): F7 regime (in review), F8 three strategies + `manage` hook (in review, disabled), F9 backtest + cost model (done), F11 scanner on fixtures (ready for T2; no route/UI), F6 DecisionGate (building), F10 approvals/paper/kill switch (building), F12 candle store, F3 real data (building), F13 Ideas screen (building).
Gaps: daily orchestrator and run record/replay; market-mode layer and No-trade panel; evening position review service and UI; journal and weekly/monthly reports; strategy registry (lifecycle, evidence labels, decay watch); event-date feed; cross-sectional rank context (needed by `momentum_rank`); reduced-mode and drawdown-ladder rules (owner decision first).
| Phase | Content | Size | Depends on |
|---|---|---|---|
| P0 | Real data in (F3/F12) and F9 evidence runs of the three F8 strategies on real history (owner runs the backtest) | (existing) | - |
| P1 | Daily orchestrator: evening run, data check, market mode, run record, `replay` | M | P0 |
| P2 | Ideas + Blocked + No-trade panels wired to the real scan (F11 route, F13 UI) | M | P1 |
| P3 | Evening position review (section 4.1) with exit/stop proposals through approval | M-L | P1, F10 |
| P4 | Journal and weekly/monthly reports incl. index-fund comparison | M | P3 |
| P5 | Strategy registry: lifecycle states, evidence labels from F9, decay watch, suspend flow | M | P0, P4 |
| P6 | Event-date feed + results-in-hold rule | M | owner answer Q-2 |
| P7 | Universe rank context + `momentum_rank` monthly rebalance | L | P5 |
| P8 | Research strategies (`turn_of_month_index`, `results_drift`, `insider_buy_follow`): spec -> F9 -> paper, one at a time | M each | P5 (P6 for two of them) |
| Later | F&O defined-risk spreads only after the readiness bar | L | all |

## 9. The strategist must never
Place an order without the gate and the owner's approval; widen a stop or average down; add size after a loss; propose ideas from forming bars or intraday noise; force ideas to fill the screen; hide a block, a low evidence label or missing data; guess missing data; change parameters without a new version and trial count; use the words sure, safe, guaranteed, tip, buy now; imply SEBI registration or certainty; suggest undefined-risk options, futures for this account, or intraday trading; use scraped or unofficial data; run an AI model in the decision path (unless the owner decides otherwise, [Q-5]); relax any limit (only the owner can, with an ADR).

## 10. Assumptions to test or confirm (unproven numbers)
A-1 entry window after the first minutes of the session (opening volatility), length to set by the owner. A-2 reduced mode = 0.5% risk and 1 new entry a day. A-3 turn-of-month index trade allowed in Careful mode (only if it ever passes evidence). A-4 the protective stop is placed with the entry (paper engine now; live stop order design is a tech-lead/risk-guardian question). A-5 stress rule: break-even stop once open profit >= 1R. A-6 drawdown ladder at 10% below starting cash. A-7 all decay thresholds in 6.2. Also every strategy default in F8/F8b (all UNVERIFIED).

## 11. Acceptance criteria seeds (for the planner)
- [ ] Same data snapshot + same config hashes -> identical run output (replay test).
- [ ] Market mode table 2.1 is exhaustive: every F7 state maps to exactly one mode; Unknown/stale -> No data -> zero ideas.
- [ ] No idea is shown whose gate pre-check fails; it appears in Blocked with the rule id.
- [ ] Ideas list length <= `max_results`; zero ideas renders the No-trade panel with counts that add up to the universe size.
- [ ] Every Why panel starts with rupee risk and contains none of the forbidden words (snapshot test).
- [ ] Position review: rule order of 4.1 is tested one case per row; a stop is never lowered; an exit is never blocked by an entry limit.
- [ ] A forming (unclosed) bar never reaches a strategy or the regime classifier.
- [ ] A strategy in Suspended or Retired produces no new ideas; its open positions keep their stops.

## 12. Questions for the owner (plain language; my recommendation in bold)
1. **When should approved entries be placed?** (a) right at the open; (b) after the first few minutes settle; (c) as an order left overnight. **Recommend (b)**: prices jump most at the open; an overnight order cannot get a fresh-price check.
2. **If a company's results come out while we hold its shares?** (a) sell the day before; (b) hold and show a warning. **Recommend (a)** for every strategy except the results one: results can gap the price past the stop and lose more than Rs 1,000.
3. **Adding more shares to a winning trade?** (a) never; (b) allowed later with strict rules after 100 paper trades. **Recommend (a) for now.**
4. **In weaker markets ("Careful" mode)?** (a) only rank ideas lower; (b) also halve the risk to Rs 500 and allow 1 new trade a day. **Recommend (b)**: smaller bets when odds are worse. Needs new settings.
5. **Should an AI model ever be used while the app runs?** (a) never; (b) only to help word journal notes, never to pick trades. **Recommend (a)**: rules can be checked and replayed; AI answers cannot.
6. **How should daily data arrive?** (a) you run the import each evening; (b) the app fetches from official APIs on a schedule and shows status. **Recommend (b)** with (a) as backup; without data the app correctly says "no trade".
7. **If the paper account falls 10% below Rs 1,00,000?** (a) keep going; (b) pause new entries until you review. **Recommend (b).**
8. **When a strategy goes "under watch" or breaks its limits?** (a) the app suspends new entries automatically and tells you; (b) it only suggests and you decide. **Recommend (a)**: it only stops new entries, it never sells.
9. **Which research ideas to study after the first three?** (a) momentum ranking (most evidence, bigger build); (b) turn-of-month index test (cheapest); (c) results drift; (d) insider buying. **Recommend (b) then (a)**: a cheap test first, then the best-evidenced idea.
