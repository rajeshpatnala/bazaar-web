# Live-trading risk readiness (risk-guardian design review, 2026-12-04)

Commit: 3340509 (working tree at review time; no PR)
Requested path `.agents/research/live/risk-readiness.md` was refused by the reviewer write scope; this file is the copy
the manager can move there.
Scope: what must hold to protect capital before Bazaar sends a single live order. Inputs: `config/risk.toml`,
`docs/strategy/F6-risk-gate-rules.md`, `.agents/research/strategies/daily-strategist.md` sections 4-5 and 10-12,
`bz-trading-discipline` (G-table, override policy, readiness bar, automation safety), `bz-execution` (kill switch,
reconciliation, runtime lock, paper fills), `config/charges.toml` (equity delivery rates), `.agents/decisions.md`.
Not investment advice. Limits reduce damage; none of them makes a trade safe. All rupee examples use Rs 1,00,000.

Status words: **Owner-decided** = owner set it (date given). **Owner-confirmed** = owner accepted a default.
**UNVERIFIED** = default nobody has confirmed yet; the owner reviews these with us. My call: **Confirm**, **Tighten**,
**Define** (the meaning is unclear) or **Source** (needs a cited broker/SEBI source).

## 1. Current limits in plain words

### 1a. Money limits (`[limits]`, ceilings in `[hard_limits]`)
| Key (rule, override) | Plain words | At Rs 1,00,000 | Status | My call and why |
|---|---|---|---|---|
| `max_risk_per_trade_pct` = 1 (G02, Hard) | If the stop is hit, one trade may lose at most this, charges and slippage included | Rs 1,000. Entry Rs 500, stop Rs 490, cost floor Rs 60: qty = floor(940/10) = 94 shares (then G14 cuts it, below) | Owner-decided 2026-11-18 | **Confirm.** For the first live phase apply a live size factor of 0.5 (Rs 500) on top (M2, Q1). It is a stop-distance plan, not a loss cap: a gap through the stop loses more (1e). |
| `max_daily_loss_pct` = 3, `on_daily_loss = lockout_entries` (G03, Hard) | When today's loss (closed plus open, after charges) reaches this, no new entries until the next session; exits still allowed | Down Rs 3,000 today = no new trades; you may still sell | Owner-decided 2026-11-18 | **Confirm.** Plain warning: it stops *new* trades; it does not stop the loss on trades already open. |
| `max_weekly_loss_pct` = 6 (G19, Hard) | Same as daily, over the IST week; entries locked until Monday | Down Rs 6,000 this week = no new trades until Monday | Owner-decided 2026-11-19 | **Confirm.** Two full-loss days end the week; intended. |
| `max_open_positions` = 3 (G04a, Soft) | At most this many trades open at once | 3 stocks | Owner-decided 2026-11-19 (its ceiling still marked unverified) | **Confirm** for paper; 2 for the first live phase (Q3). Soft = one typed override can exceed it; in the first live phase overrides should be off (Q4). |
| `max_total_open_risk_pct` = 3 (G04b, Hard) | Sum of what all open trades lose if every stop is hit | 3 trades x Rs 1,000 = Rs 3,000 | **UNVERIFIED** | **Confirm 3 for paper; Tighten to 2 for the first live phase.** At 3 it equals the daily limit: all stops hit on one day uses the whole day, and any slippage or gap pushes past 3%. |
| `max_position_value_pct` = 25 (G14, Soft) | One stock may hold at most this share of the account | Rs 25,000 per stock; the Rs 500/490 example drops from 94 to 50 shares (risk about Rs 500) | Owner-decided 2026-11-19 | **Confirm.** Main defence against gaps on tight stops. Three positions at the cap = Rs 75,000 invested; see 1e. |
| `max_orders_per_minute` = 4 (G16, Hard) | Our own order-rate cap | 4 orders in any minute | **UNVERIFIED**, no source | **Source.** Far below Kite's documented 10/sec and 400/min (bz-execution summary, itself unverified). Cite the Kite page and the SEBI/NSE retail-algo threshold before live. |
| `max_orders_per_day` = 12 (G16) | Orders per day, counting entries, stops, exits, cancels, modifies | 12 | **UNVERIFIED** | **Define.** With 3 entries a day, each may need entry + stop + modify + exit + cancel = 5 calls, so 12 can run out by afternoon. Exits and cancels must never be refused by our own cap (M7). |
| `max_notional_per_order_inr` = 25000 (G16) | Largest single order in rupees | Rs 25,000 | **UNVERIFIED** | **Confirm.** Matches G14 at Rs 1,00,000; keep it a fixed rupee amount so a bigger deposit does not raise it silently. |
| `min_charges_slippage_buffer` = 60 | Sizing assumes at least Rs 60 of round-trip cost | Rs 60 | **UNVERIFIED** (meaning owner-decided 2026-11-23) | **Confirm as a floor.** From `charges.toml` (delivery: STT 0.1% each side, exchange 0.00307%, stamp 0.015% buy, DP Rs 15.34 per sale) a Rs 25,000 round trip costs about Rs 71, plus 5 bps slippage each side (about Rs 25) = about Rs 96. Sizing uses max(cost model, floor), so the real cost wins for big orders. My arithmetic; rates not checked against NSE/SEBI circulars. |
| `cap_equity_at_starting_cash` = true | Sizing never uses more than the starting cash, even after profits | Profits never raise the Rs 1,000 budget | **UNVERIFIED** (owner Q2 default) | **Confirm.** Needs a live-capital meaning (M1). |

### 1b. Behaviour guards (`[behaviour]`, `[options]`)
| Key (rule) | Plain words | At Rs 1,00,000 | Status | My call |
|---|---|---|---|---|
| `cooloff_after_losses` = 2, `cooloff_until = end_of_session` (G08, No) | Two losing trades in a row = no new entries for the rest of the day | Two Rs 1,000 losses = Rs 2,000 lost, then a pause, before the Rs 3,000 lockout | 2: Owner-decided 2026-11-19; `cooloff_until`: **UNVERIFIED** | **Confirm both.** The skill G-table default is 3; 2 is stricter and correct. |
| `allow_stop_widening` = false (G09, Hard) | A stop may only move toward profit | Rs 490 stop may go to Rs 495, never Rs 480 (Rs 1,000 risk would become Rs 2,000) | Loader refuses true | **Confirm.** |
| `allow_averaging_down` = false (G11, Hard) | No buying more of a stock below your average price | Holding 50 at Rs 500, price Rs 470: buying 50 more is refused | Loader refuses true | **Confirm.** |
| `entry_zone_tolerance_bps` = 0 (G10, No) | Buy only inside the planned range; above it = missed | Zone Rs 495-500, price Rs 501 = missed, re-scan | **UNVERIFIED** | **Confirm 0.** Any tolerance is chasing by another name. |
| `reentry_lockout_minutes` = 60 (G17, No) | After a losing exit, no re-entry in that stock for 60 min | Stopped out at 10:15 = no entry in that stock before 11:15 | Owner-decided 2026-11-19 | **Confirm.** For daily swing, "rest of session" is worth considering later; not a blocker. |
| `max_new_entries_per_day` = 3 (G18, No) | At most 3 new trades a day; exits never blocked | 3 | Owner-decided 2026-11-19 | **Confirm.** First live phase: 1 a day (Q1 c). |
| `allow_naked_short` = false (G13, No) | No selling options without a capped loss | A naked short can lose more than the whole Rs 1,00,000 | Loader refuses true | **Confirm.** Strategist also rules out futures and intraday for this account. |

### 1c. Data, events, evidence, exposure
| Key (rule) | Plain words | Status | My call |
|---|---|---|---|
| `block_ban_list`, `ban_list_max_age_hours` = 24 (G06, No) | No new F&O position in a banned stock; list older than 24 h = refuse | 24 h **UNVERIFIED** | **Confirm.** Mostly irrelevant for cash-only equity; keep it fail-closed. |
| `block_results_days`, `block_policy_days`, `expiry_day_no_new_after_ist` = 13:30 (G07, Soft) | No new entries on results days (and the session before), RBI policy, Budget | 13:30 **UNVERIFIED**; `events.toml` content unverified | **Confirm**, and add the holding rule (Q7). A 15% results gap on a Rs 25,000 holding = Rs 3,750, nearly 4x the Rs 1,000 plan. |
| `max_quote_age_secs` = 5, `max_snapshot_age_secs` = 10 (G15, No) | Quote older than 5 s or snapshot older than 10 s = refuse | **UNVERIFIED** | **Confirm.** |
| `min_oos_trades` 30, `min_profit_factor` 1.3, `min_expectancy_r` 0.1, `require_walk_forward_pass` (G01, Paper) | 30 out-of-sample trades, PF >= 1.3, +0.1 R per trade after costs, walk-forward pass; overridable as exploratory in paper only, never live | **UNVERIFIED** (equal to skill defaults) | **Confirm.** Live must refuse any strategy whose evidence is fixtures only. |
| `max_sector_pct` = 30, `max_correlated_positions` = 2, `correlation_threshold` = 0.7, `correlation_window_days` = 60 (G05, Soft) | Limit bets on one sector and on stocks that move together | All **UNVERIFIED** | **Define** `max_sector_pct` (Q11): "share of capital at risk" can mean Rs 2,000 / Rs 1,00,000 = 2% (never binds) or two of three open risks = 67% (always binds). Then confirm. |

### 1d. Execution and overrides (`[execution]`, `[override]`)
| Key | Plain words | Status | My call |
|---|---|---|---|
| `approval_ttl_secs` = 300 | An approval older than 5 min is void | Owner-confirmed 2026-11-22 | **Confirm.** |
| `max_quote_drift_bps` = 50 | Price moved more than 0.5% since the idea = the gate runs again | Owner-confirmed 2026-11-22 | **Confirm.** Rs 500 entry: past Rs 502.50 forces a fresh check. |
| `max_orders_per_second` = 1 | One order per second | Owner-confirmed 2026-11-22 | **Confirm**; sources for broker/SEBI thresholds still to cite. |
| `kill_allow_reduce_only` = true, `breaker_engages_kill_switch` = true, release phrase | Kill switch stops new orders, still lets you sell; a daily-loss trip engages it; release needs the typed phrase | Owner-confirmed 2026-11-22 | **Confirm.** |
| `paper_starting_cash_inr` 100000, slippage 5 bps equity, participation 0.1, stale 5 s, MIS square-off 15:15 | Paper realism | Owner-confirmed 2026-11-22 | **Confirm**; 5 bps is a model: readiness must compare it with measured slippage (strategist 6.2: alert at 2x). |
| `override.max_per_day` 1, `max_per_week` 3, `size_factor` 0.5, `confirm_delay_secs` 10 | One override a day, three a week, half size, 10 s wait | **UNVERIFIED** | **Confirm for paper; 0 overrides in the first live phase** (Q4). The 30-character note minimum is a code constant (`crates/risk/src/override_.rs:19`) that config cannot loosen; acceptable. |

### 1e. What the limits do not cover (why section 2 exists)
Three positions at the G14 cap (Rs 25,000 each, Rs 75,000 invested), each with a stop 4% away = Rs 1,000 risk, Rs 3,000
total (G04b at its limit). An 8% market gap-down at the open loses Rs 6,000 = 6% in one morning: the daily 3% is passed
before the gate can act and the weekly 6% is used up. A stock locked at its lower circuit cannot be sold at all. None of
G02, G03, G04b or G19 caps this; they only stop new entries.

## 2. Missing limits for live use
None exist in `config/risk.toml` today. Each needs a key with `source` and `verified_on`, a Hard or No level, and a
`[hard_limits]` ceiling where it is a number. Defaults are my proposals, all UNVERIFIED.
| # | Missing limit | Proposed key and default | Why, in rupees |
|---|---|---|---|
| M1 | Live capital cap | `[live] capital_inr` (100000); sizing base = min(this, broker available cash, starting cash) | Otherwise percentages apply to whatever sits in the broker account: a Rs 5,00,000 deposit would turn the Rs 1,000 limit into Rs 5,000 with no decision. |
| M2 | Live size factor, first phase | `[live] size_factor` = 0.5 for the first 20 live sessions / 30 live trades, `semi_auto` included (today only `auto_size_factor` is planned, and it is absent too) | First live trades risk Rs 500 while slippage and fills are unmeasured. |
| M3 | Gross exposure cap | `limits.max_gross_exposure_pct` = 60 | 1e case: Rs 60,000 x 8% gap = Rs 4,800 instead of Rs 6,000. |
| M4 | Gap-stress check | `limits.max_gap_loss_pct` = 5 at `gap_stress_pct` = 10 | Sum of holdings x 10% must stay under Rs 5,000, even when stops look tight. |
| M5 | Drawdown ladder (strategist A-6, Q-7) | `limits.drawdown_pause_pct` = 10 (pause entries, review), `drawdown_stop_pct` = 15 (back to paper, ADR to return) | Rs 90,000 = pause; Rs 85,000 = live stops. Today nothing stops a slow bleed of Rs 6,000 a week. |
| M6 | Monthly loss limit | `limits.max_monthly_loss_pct` = 8 | Three Rs 6,000 weeks = Rs 18,000 in a month with every weekly limit "respected". |
| M7 | Reserved exit capacity | Exits, stop placements and cancels never refused by our per-minute/per-day caps (or a reserved budget), always under the broker's limit | 12 orders/day used by entries and modifies would leave the kill switch unable to cancel, or the owner unable to exit a falling Rs 25,000 holding. |
| M8 | Allowed products and segments | `[live] allowed_products = ["CNC"]`, `allowed_segments = ["equity"]`; MIS, MTF, NRML, F&O refused | Leverage turns Rs 25,000 into Rs 1,00,000+ exposure; a 5% move then costs Rs 5,000. |
| M9 | Order types | LIMIT entries with a marketable-limit band; MARKET/SL-M only with `market_protection` set | A market order in a thin stock can fill 2-3% away: Rs 500-750 extra on Rs 25,000. |
| M10 | Broker-side protective stop | Every live position has an SL/GTT at the broker before the entry counts as complete; missing stop = kill switch (automation-safety item 6, applied to `semi_auto` too) | If the Mac sleeps or the server crashes, a server-only stop protects nothing. |
| M11 | Gap-through-stop rule | Open loss above `max_loss_multiple_of_plan` = 1.5 x planned risk = immediate exit proposal (approval still required) plus alert | A Rs 1,000 plan showing Rs 1,500 loss at the open is a broken plan, not a trade to hope on. |
| M12 | Liquidity (G12, No) | `[liquidity] min_adv_inr`, `max_position_pct_of_adv`, `max_spread_bps` from real data, never zero | Deferred in F6, not built. A Rs 25,000 order in an illiquid stock may be unsellable at the stop. |
| M13 | Circuit-band entry refusal | No entry within `min_distance_from_circuit_pct` = 2 of the price band | A stock near its lower band can freeze; the stop never fills. |
| M14 | Reject and slippage tripwires | `kill_on_rejects` = 3 per session; `max_fill_slippage_bps` = 50 per fill (alert plus kill switch) | Repeated rejects or bad fills mean the broker link or the cost model is wrong. |
| M15 | `[readiness]` thresholds | Readiness-bar numbers (40 days, 50 trades, PF 1.3, DD 10%, override rate 10%, journal 95%) as keys | The skill requires them in `risk.toml`; absent today, so a readiness check has nothing to read. |
| M16 | Cash buffer | `limits.min_cash_buffer_inr` = 5000 | Keeps money for charges, DP fees and a forced exit; avoids `MarginException` mid-exit. |

## 3. Go-live blockers and veto conditions

### 3a. Blockers (each true, shown by a test, drill record or ADR, before `live-trading` is ever built)
| # | Blocker | Evidence required |
|---|---|---|
| B1 | Paper-to-live readiness bar met, computed by code from ledger, journal and audit log (`bazaar-cli readiness`), never self-declared. Today `readiness_report` is hardwired `Tri::Known(false)` (`crates/cli/src/compose.rs:59`, `crates/execution/src/gate_adapter.rs:415`), the correct safe state until then | Stored report with inputs hash; gate reads it |
| B2 | Every UNVERIFIED key in section 1 confirmed by the owner, rate limits cited from Kite/SEBI/NSE, file-level `verified_on` bumped through an ADR | `DECISIONS.md` ADR listing every key |
| B3 | `[hard_limits]` ceilings enforced outside the owner-editable file (compiled constants, or a hash pinned in an ADR and checked at start). Today raising a ceiling is one text edit (see the comment above `[hard_limits]` in `config/risk.toml`) | Test: a raised ceiling in `risk.toml` is refused at load |
| B4 | Missing limits M1-M12, M15, M16 built; M13-M14 may follow in the first live month only by an owner ADR | Gate/loader tests per key, each refusal naming its rule |
| B5 | Append-only audit and ledger: INSERT OR REPLACE hole closed (RG-217-1, slice 2e, AC-45) | Merged slice with tests |
| B6 | Breaker fails closed on an unreadable trip row (RISK-179-1, due in BZ-F10-S10) | Test: corrupt trip row = entries blocked |
| B7 | Idempotent intent replay (CR-183-4 / BZ-512) and client-tag dedupe at the broker; the system never re-sends | Test: retry after timeout never creates a second order |
| B8 | Reconciliation at startup, after login, after `Unknown`, every N minutes; orphan or mismatch engages the kill switch | bz-execution reconciliation tests on fixtures |
| B9 | Runtime lock: `live-trading` in no `default` (true today in broker, cli, server, risk `Cargo.toml`); `LiveExecutor` needs all three tokens; LIVE badge always visible | CI feature check; UI test |
| B10 | Broker-side stop (M10) designed and tested on fixtures, including GTT/SL behaviour on a gap | ADR plus fixture tests |
| B11 | SEBI retail-algo checklist in `config/compliance.toml` complete (static IP, daily manual 2FA, broker permission, OPS under thresholds) | Checklist fresh within `max_age_days` |
| B12 | Real data behind G01, G06, G07, G12, G15, X03 (they fail closed today: safe for paper, but live would have nothing real behind them) | Integration tests on recorded fixtures |
| B13 | Paper results count only from the post-BZ-F10-S10 ledger (lots, realised P&L); earlier paper days do not count toward the 40 days | Readiness report excludes earlier epochs |
| B14 | All drills in section 4 passed and recorded within the last 30 days | Drill log |
| B15 | Approval-proof integrity: the kit approval proof was reported forgeable (PR 220, security BLOCK, merged by the owner 2026-12-01). Security reviewer confirms it touches agent tooling only, not the app's order approval or the ADR/owner-approval path for limit changes | Security reviewer sign-off |

### 3b. Veto conditions (I block any change that does any of these, paper or live, "temporary" included)
1. Moves a rule to a looser Override level than the G-table, or adds a `skip_gate`, `force`, `auto_approve` or test flag reachable in a release build.
2. Raises a `[limits]` value or a `[hard_limits]` ceiling without an ADR and the owner's explicit approval, or loosens any limit mid-session (loosening applies next session only, with typed confirmation).
3. Adds `live-trading` to any `default` feature, or lets the mode change through an env var, CLI flag or HTTP route.
4. Lets any path reach an `Executor` (paper included) without the gate, or without the re-run at approval time with fresh prices.
5. Lets the UI or a caller supply quantity or rupee risk that the gate trusts.
6. Makes a lockout (G03, G08, G17, G18, G19, kill switch, breaker) reset on restart, at midnight UTC, or by any route other than its documented release.
7. Blocks or rate-limits an exit, a stop tightening or a cancel when risk would otherwise grow.
8. Fails open on missing data, a stale quote, an unreadable config, kill-switch state or breaker row.
9. Uses `f64` for rupees, or sets paper charges/slippage to zero without the "unrealistic paper settings" banner.
10. Allows overrides in `auto`, or an override without a typed reason written to the audit log before the order.
11. Enables `auto` before the `semi_auto` -> `auto` readiness row, the compliance checklist and the explicit opt-in.
12. Hides the stop, rupee risk, low-evidence label or disclaimer on a recommendation or approval screen.

## 4. Drills the owner should rehearse
Run first in paper with fixtures (agents never touch the broker or `data/`); repeat D6-D11 once in the first live week
with the smallest possible order. Record each with date, result and time taken. Before go-live, then monthly, and
after any change to `execution`, `broker` or `risk`.
| # | Drill | Steps | Pass when |
|---|---|---|---|
| D1 | Kill switch by button and hotkey | Open a paper position and a working order; press Ctrl+Shift+K and confirm | Working order cancelled; new entry refused with the rule shown; a reduce-only sell still goes through; status bar shows engaged within 2 s |
| D2 | Kill switch survives restart | Engage, quit, start again | Still engaged; entries refused; release only with the exact phrase; release in the audit log |
| D3 | Daily-loss lockout | Paper day with losses reaching Rs 3,050 (realised plus open) | Entries refused with "down Rs 3,050, limit Rs 3,000"; exits allowed; kill switch engaged (breaker setting); survives restart; clears only at the next IST session |
| D4 | Cool-off and re-entry | Two losing paper trades in a row; then re-enter the stopped stock | Rest-of-day pause after the second loss (G08); same-stock re-entry refused for 60 min (G17) |
| D5 | Weekly lockout | Paper week reaching Rs 6,000 loss | Entries refused until Monday; restart does not clear it |
| D6 | Session expiry | Let the Kite session lapse in market hours | Sends blocked, plain message, prompt to log in; nothing retries in a loop |
| D7 | Network loss mid-order | Disconnect right after approving | Order shows Unknown, not filled; reconciliation adopts the broker's state; no second order |
| D8 | Reconciliation mismatch | (live week) sell a holding in the Kite app outside Bazaar | Mismatch detected, kill switch engaged, both views in the audit log, entries blocked until acknowledged |
| D9 | Broker-side stop without Bazaar | (live week) with a position and its SL/GTT, shut the Mac | Stop visible and active in Kite web/app |
| D10 | Manual flatten without Bazaar | Close all positions from Kite web/app with Bazaar off | Done within 2 minutes; Bazaar then reconciles and records it |
| D11 | IP change | Switch to another network (mobile hotspot) | Order call rejected; kill switch engaged; plain message about the whitelisted IP |
| D12 | Approval expiry and price drift | Approve and wait over 5 min; separately let price move over 0.5% | Expired approval refused; drift forces a fresh gate run showing the new rupee risk |

## 5. Owner questions (options; my recommendation in bold)
| # | Question | Options | Recommendation |
|---|---|---|---|
| Q1 | How big should the first live trades be? | (a) full rules: Rs 1,000 risk, 3 new trades a day; (b) a smaller live account (Rs 25,000) with the same percentages; (c) the full Rs 1,00,000 account at half size (Rs 500 risk) and 1 new trade a day for the first 20 live sessions | **(c)**. Option (b) leaves a Rs 250 budget where the Rs 60 cost floor eats a quarter and most setups size to zero. |
| Q2 | How should the hard ceilings be protected? | (a) built into the program, a change needs code plus ADR; (b) kept in the file, their hash recorded in an ADR and checked at start; (c) as today, one text edit | **(a)**. A ceiling you can raise in a text editor after a bad day is not a ceiling. |
| Q3 | Open positions and total open risk in the first live phase? | (a) 3 / 3%; (b) 2 / 2%; (c) 2 / 3% | **(b)**, raised later only by ADR after the first live month. |
| Q4 | Overrides in the first live phase? | (a) as paper: 1 a day, 3 a week, half size; (b) none for the first 20 live sessions; (c) none ever in live | **(b)**, then review with the override analytics. |
| Q5 | How should the protective stop sit at the broker? | (a) GTT trigger placing a limit sell with a wide band; (b) SL order re-placed each morning (day validity); (c) only inside Bazaar | **(a)** with a morning check that it exists. Never (c). Kite GTT/SL behaviour on a gap must be confirmed from the Kite docs first (unverified). |
| Q6 | Drawdown ladder? | (a) none; (b) pause at Rs 90,000 (10% down), back to paper at Rs 85,000 (15%); (c) pause at 10% only | **(b)**. |
| Q7 | Results while holding? | (a) sell before results; (b) hold with a warning | **(a)**, as the strategist recommends: one results gap can cost 3-4x the plan. |
| Q8 | Exits and cancels against our order caps? | (a) counted like entries; (b) never blocked by our caps, only the broker's | **(b)**, and confirm 4/min and 12/day with a cited Kite/SEBI source. |
| Q9 | Gross exposure and gap stress? | (a) no new limit; (b) max 60% invested and a 10% gap may not cost over 5% (Rs 5,000); (c) max 75% invested only | **(b)**. |
| Q10 | What may live trade? | (a) cash delivery (CNC), long only; (b) also intraday (MIS); (c) also F&O defined-risk spreads | **(a)** until the readiness bar is met again for anything else. |
| Q11 | How is the sector limit measured? | (a) sector share of money invested (Rs 25,000 of Rs 75,000 = 33%); (b) sector share of total open risk; (c) sector risk as a share of the account | **(a)** at 30%: it binds when two of three holdings share a sector, which is the point. |
