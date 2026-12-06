# Practice (paper) app: whole-app test plan

Written 2026-12-04 by the architect (design planner), document only, owner-approved the same day. Based on `.agents/plans/LIVE-and-base-webapp.md` (Goal M1, A1-A5, AC-361 to AC-465, pre-mortem) and `.agents/plans/F10-slice10.md` (AC-1 to AC-47, Cost and charges), `config/risk.toml` and `config/charges.toml` as of develop on this date.

**This is a plan, not a test run.** Nothing here has been executed. The tester still writes and runs the real tests later (the three T2 passes in `LIVE-and-base-webapp-tests.md` and the F10 T2), with fakes, mock servers and temp databases. The owner's walkthrough (section 7) comes after those pass, on real data in paper mode. Rupee figures below are worked examples for checking by hand; the exact paise always come from the app's own charges and P&L code and their unit tests, never from this sheet.

## 1. Readiness conditions (all must hold before the owner walkthrough; R1-R5 before the tester's final T2)

| # | condition | how to check | why |
|---|---|---|---|
| R1 | All F10-slice10 rows merged (incl. 2e, 5, 6, 7, 8, 9) and the F10 T2 signed off | `just feature F10`, board | F10: no paper day counts and no first fill before this |
| R2 | Track A slices 0-44 merged; slice 33 (switch-on) merged only after T2-1, T2-2, T2-3 pass | `just status`, board | Plan: production fill impossible until 33 |
| R3 | Owner inputs answered and recorded: O1 (Kite app, redirect `http://127.0.0.1:8787/api/v1/kite/callback`), O2 decision record (current rates on history, labelled approximate), O3 events rows, O4 sector map, O5 universe, O6, O9 (cash Rs 1,00,000), O12 risk.toml walk-through, O13, O14 | `.agents/decisions.md`, plan "Owner answers" | Each one blocks a gate input or a slice |
| R4 | Every `config/*.toml` key used by the gate has `source` and `verified_on`; `events.toml` not expired; NSE holiday list covers the test dates (O11 for 2027) | config review by quant-reviewer | An expired or placeholder file blocks every idea (G07) |
| R5 | CI green on develop: Rust tests, web tests, typecheck, OpenAPI drift | CI page | A5 |
| R6 | Build has no `live-trading` feature; `[mode]` in risk.toml is `paper`; server binds 127.0.0.1 only | build log, startup log line | Never-break rules |
| R7 | Owner runbook (slice 40) exists and matches the screens | read `docs/` runbook | Walkthrough follows it |
| R8 | No open critical or high finding on any merged slice; risk-guardian and quant-reviewer APPROVE on their PRs | board, `just next` | merge-check rule |
| R9 | Owner has stored Kite secrets himself (`just set-secret`, HUMAN-ONLY) and created paper session P#1 | owner confirms | Agents never touch secrets or `data/` |
| R10 | The walkthrough day is an NSE trading day, and the owner can stay from before 09:15 to after 15:30 IST | NSE calendar | Fills, marks, square-off at 15:15 need market hours |

## 2. Who tests what

| layer | who | where | data |
|---|---|---|---|
| Unit, component, in-process router, adapter tests | developers (with each slice), tester (T2) | CI and worktrees | fakes, fixtures, mock Kite server, temp SQLite files |
| End-to-end in-process (slice 33) | dev-execution, tester | CI | fake clock, fake quotes, temp data dir |
| Demo mode UI (testable today) | tester, owner | `pnpm dev:demo` | invented fixtures in `web/src/demo/samples/` |
| Real-data walkthrough | owner only | his machine, his `data/`, paper mode | real Kite quotes and history |

Agents never run HUMAN-ONLY recipes, never use the live broker and never open the owner's `data/`. Every step that needs those is in the owner's walkthrough.

## 3. End-to-end scenarios (tester: automated on fakes; owner: same flow on real data)

Every refusal must name the rule that refused (known-pitfalls #5, owner rule 2026-11-23). Every money step checks all fields that move (section 5 list).

| id | scenario | steps | expected result | criteria |
|---|---|---|---|---|
| E1 | Login | open app, sign in, Connections, "Log in to Kite", finish on Kite, come back via callback | session cookie set; Connections shows Kite connected with token time; no token or key in page, log or error text | A1, A5, slice 7 |
| E2 | Data load | after login the daily refresh job runs (instruments, bars, bhavcopy, ban list) | Connections shows each source with its age and `verified_on`; a failed source shows its reason, never "ok" | slice 22, 39 |
| E3 | Scan and ideas | wait for the scheduled scan or open Ideas | each idea shows Why, the gate result (allowed, low evidence, blocked, skip) and data age; estimated buy and sell charges, net gain at target, total loss at stop | A1, O2 owner answer |
| E4 | Blocked idea | tester sets each gate input Unknown or stale in turn: quote, ban list, events, evidence, sector, margin, portfolio snapshot | idea blocked, no quantity and no rupee risk, the blocking rule named (for example G15 quote age, G07 events) | A3 |
| E5 | Below minimum gain | idea whose net gain at target after charges is under Rs 1,000 within the limits | "skip" with the reason; size not raised past limits; target not stretched | owner rule 2026-11-25 |
| E6 | Propose | click Propose on an allowed idea | client sends only idea id and Idempotency-Key; dialog shows stop, rupee risk, charges, low-evidence label, disclaimer and mode badge from the server snapshot before Approve is enabled | AC-362, AC-363, design note |
| E7 | Approve and fill | click Approve within the TTL (300 s) | gate re-runs with a fresh quote; exactly one paper fill; order row `filled`; position, cash, charges and P&L move by the fill; audit chain verifies | A2, AC-10, AC-19, AC-20 |
| E8 | Reject | click Reject | no order, no ledger line, approval terminal, audit row written | A2 |
| E9 | Restart with state | stop server, start again | positions, cash, orders, approvals, kill switch and breaker latch identical; audit chain verifies on open | A2, AC-11, AC-25 |
| E10 | Exit | Positions, Exit on a holding, review dialog, Approve | reduce-only order fills; offered qty never above held minus pending exits; server caps it; no entry-only rule (orders per day, position cap, kill switch) blocks it | A4, AC-381 |
| E11 | Stop breach | mark crosses the stop | alarm shows; a pre-filled pending exit appears; nothing is sent until the owner clicks Approve | AC-382, O7 |
| E12 | Target reached | mark reaches the target | alarm and pre-filled exit as in E11 (per slice 31); no auto-sell | slice 31, O7 |
| E13 | MIS square-off | open an MIS position, leave it past 15:15 IST | square-off order sent by the paper path, fills, position flat; if still working 120 s after due, an alarm (O8) | RISK-142-2, AC-25 |
| E14 | Approval expiry | propose, wait past 300 s by server time, click Approve | Approve disabled from `server_time`; if forced, server refuses `approval_expired` and the UI names it | AC-371 |
| E15 | Quote drift | quote moves between dialog open and Approve | `quote_drifted` answer; dialog shows the new rupee risk; a new click is needed | AC-362 |
| E16 | Reload then propose | propose, reload the page, propose the same idea again | server returns the open intent and its approval; no second intent or approval | AC-364 |
| E17 | Session rules | call every route without a session | 401 everywhere except `/healthz`, `/auth`, `/api/v1/kite/callback`; no route places an order; OpenAPI lists no order-placing route | A5 |
| E18 | Paper session switch | stop server; `bazaar-cli paper-session list`, `new`, `resume <n>` (owner, HUMAN-ONLY) | refused while any position or non-terminal order exists, naming the rule, one audit row; refused while server runs (DB not opened); resumed session has exactly its old cash and positions; day and week loss still count all sessions | AC-5 to AC-8, AC-36 to AC-40 |
| E19 | Disclaimer and wording | visit every screen and dialog | disclaimer visible; no "guaranteed", "sure", "risk-free"; no SEBI registration claim | never-break rule, AC-459 |
| E20 | Demo isolation (today) | `pnpm dev:demo`, try every screen and the scenario switch | DEMO banner on every route and DEMO tag in each dialog; Approve says "Not approved. Demo only: nothing was sent or recorded."; no request reaches a server | AC-451 to AC-465 |

### Criteria coverage

| criteria | scenarios and drills |
|---|---|
| Goal M1 | E1-E3, E6-E10, E9, D4 |
| A1 | E1, E3, D3 |
| A2 | E7, E8, E9, D1 |
| A3 | E4, D2 |
| A4, AC-381 | E10, D4c |
| A5 | E17 |
| AC-361, AC-364 | E16, D6 |
| AC-362, AC-363 | E6, E15 |
| AC-371, AC-372 | E14, D4 |
| AC-382 | E11, D2 |
| AC-411 to AC-413, AC-431, AC-432 | D4 |
| AC-451 to AC-465 | E20, S-DEMO |
| F10 AC-1 to AC-4, AC-28, AC-29 | M5 to M9, D5 |
| F10 AC-5 to AC-8, AC-36 to AC-40 | E18, D5 |
| F10 AC-10, AC-32 to AC-35 | E7, D1, D9 |

## 4. Failure drills

Pass means: the app fails safe (blocks entries, never invents a figure), says why in plain words naming the rule, and loses nothing. The tester runs each drill on fakes first; the owner repeats D1a, D3, D4c, D6a and D9 in section 7.

| id | drill | how | expected | criteria |
|---|---|---|---|---|
| D1a | Clean restart | stop and start the server with a position, a pending approval and an engaged kill switch | all three come back unchanged; the pending approval still expires on its original server time | A2, AC-11, AC-5 |
| D1b | Crash between ledger write and order row | tester: kill the process at that point (fault hook in test) | on start, reconcile closes the order from the ledger; nothing is sent twice; second start changes nothing | AC-10, AC-34 |
| D1c | Crash with an MIS position from an earlier day | restore on the next day | position due at the first usable tick, alarm until flat | AC-25 |
| D1d | Restart while the release dialog is open | open release dialog, restart, confirm | 409, switch stays engaged (a count from before a restart never matches) | AC-431 |
| D2a | Stale quote at approval | quote older than `max_quote_age_secs` (5 s) | approval refused naming G15; nothing filled | A3 |
| D2b | Unknown or stale mark | stop the quote feed with a position open | no P&L figure (never Rs 0, never last price), the reason shown; stale shows its age; breaker treats P&L as Unavailable and fails closed | AC-382, AC-4, AC-28 |
| D2c | Old reference data | ban list, events or instruments past their staleness | ideas blocked naming the input | A3 |
| D2d | Mark from an earlier IST day | morning before the first tick | P&L Unavailable, not yesterday's close | AC-28 |
| D3 | Expired Kite login | after 06:00 IST next day, open the app | UI says "login required"; ideas show data age and are blocked on quotes; existing positions show no P&L figure; nothing crashes | A1 |
| D4a | Kill switch engage paths | button, breaker trip, hotkey, repeat engage | latch stored before the cancel pass; every working entry order cancelled; count goes up on each engage; first reason kept | AC-411, AC-431 |
| D4b | Tick races the engage | tester: fill arrives just after engage | no entry fills; a partial fill keeps the filled part as a position with its charges, remainder cancelled | AC-411 |
| D4c | Exit while engaged | position open, switch engaged, approve an exit | exit allowed, dialog says why; entry Approve disabled | AC-372, AC-381 |
| D4d | Cancel write fails | tester: fault the cancel or its record | switch stays engaged, alarm, bounded retries, each outcome in the order row and the audit log | AC-412 |
| D4e | Release | typed phrase, count shown | cancelled orders stay cancelled; a new propose re-runs the gate with a fresh quote | AC-413 |
| D4f | Late release | engage again (or breaker trips) while the release dialog is open, then confirm | 409, UI still shows engaged with the new count, Confirm disabled, no automatic retry | AC-431, AC-432 |
| D5a | Daily loss limit | losses reach 3% of the day base (Rs 3,000 on Rs 1,00,000; see M8) | breaker trips, kill switch engages (`breaker_engages_kill_switch = true`), entries locked out, exits still allowed | risk.toml, AC-4 |
| D5b | Loss survives a new session | lose in P#1, create P#2, restart | day and week figures still include P#1; latch and kill switch stay; no new allowance after a trade that day | AC-5, AC-29, AC-31 |
| D5c | Weekly loss limit | 6% across the week, all sessions | entries blocked naming G19 | risk.toml G19 |
| D5d | Unreadable trip row | tester corrupts the row | stays latched until the next trading day | AC-30 |
| D6a | Double click Approve | click twice fast, or retry after a lost response | one Idempotency-Key per dialog open; one fill only | AC-361 |
| D6b | Lost response | tester drops the response | UI re-reads the stored state; never resends with a new key | AC-361 |
| D6c | Double click Propose, Exit, Engage, Release | click twice | one intent, one exit order, one engage row (count as designed), one release | AC-361, AC-364 |
| D7 | Server stops while the UI is open | stop the server mid-session | screens show unknown states, Approve disabled, no stale "ok" | AC-371, AC-457 pattern |
| D8 | Kite timeout or error | tester: mock server delays, 5xx, oversize, bad JSON, 403 token | typed error; 403 means "login required"; no retry on POST; bounded retry on GET | slice 2, 3 |
| D9 | Second copy of the server, or CLI while server runs | start two servers; run `paper-session new` while running | second refused before any DB open | AC-7, AC-35 |
| D10 | Order rate limits | 5 orders in a minute, 13 in a day, 2 in one second | refusals name G16 or the per-second limit; exits are not blocked by entry-only limits | risk.toml, A4 |
| D11 | Too many positions | a 4th entry while 3 open | refused naming G04a | risk.toml |
| D12 | Session cap | tester: a session near 9,000 lines | new buys refused naming `SessionLineCap`, alarm; exits and square-off never refused for line count | AC-26 |

## 5. Money checks with rupee examples

Settings used (from `config/risk.toml` and `config/charges.toml`, NSE equity delivery): paper cash Rs 1,00,000; risk per trade 1%; max order value Rs 25,000; max position 25%; daily loss 3%; weekly loss 6%; paper slippage 5 bps; charges: brokerage 0, STT 0.1% each side, exchange 0.00307%, SEBI Rs 10 per crore, stamp 0.015% on buy, GST 18% on (brokerage + exchange + SEBI), DP Rs 15.34 per scrip on sale. If any of these change, recompute; the figures below are about-values before the code's own rounding rule.

**Every money test checks all fields that move** (known-pitfalls #5): cash, charges total, position qty, share cost, unsold buy charges, realised result, day and week P&L, order row state and filled qty, ledger lines (charge then trade, same `ref_id`), audit row. A mismatch of 1 paisa is a fail.

| id | case | worked example | expected |
|---|---|---|---|
| M1 | Sizing | entry 2,400, stop 2,350: risk per share 50; 1% risk = Rs 1,000 allows 20 shares (Rs 48,000); max order value Rs 25,000 allows 10 (Rs 24,000) | quantity 10; rupee risk to stop Rs 500 before charges; the smaller cap wins and the dialog says which |
| M2 | Slippage | buy fills 5 bps worse: 2,400 x 1.0005 = 2,401.20; value 10 x 2,401.20 = Rs 24,012.00 | ledger trade amount -24,012.00 = qty x fill price exactly |
| M3 | Buy charges | on Rs 24,012.00: STT 24.01, exchange 0.74, SEBI 0.02, stamp 3.60, GST 0.14 | about Rs 28.51; cash 1,00,000 - 24,012.00 - 28.51 = about Rs 75,959.49 |
| M4 | Sell charges and result | sell 10 at 2,520 less 5 bps = 2,518.74, proceeds Rs 25,187.40; charges STT 25.19, exchange 0.77, SEBI 0.03, GST 0.14, DP 15.34 = about Rs 41.47 | realised = 25,187.40 - 41.47 - 24,012.00 - 28.51 = about Rs 1,105.42; cash about Rs 1,01,105.42; position qty, cost and unsold charges exactly 0 |
| M5 | Minimum net gain Rs 1,000 | same idea, target 2,520: gross 1,200 less about 70 charges = about Rs 1,130, allowed. Target 2,500: gross 1,000 less about 70 = about Rs 930 | 2,500 target shows "skip" with the reason; quantity is not raised to reach 1,000 |
| M6 | Loss at stop | stop 2,350 on 10 shares: 500 plus about 70 charges | idea and dialog show total loss at stop about Rs 570 from the server snapshot (check whether `risk_inr` includes charges, see Q3) |
| M7 | Owner worked case (F10 AC-3) | buys 10 at 100 and 10 at 80 (charge 10 each), sell 10 at 90 (charge 6) | sale result -16; rest qty 10, cost 900, charges 10; mark 90 figure -26; mark 100 figure -16; break-even 93.20 |
| M8 | Unsold buy charges (AC-2) | 10 at 100, charge 10, mark 100 | day figure -10 |
| M9 | Partial-sale rounding | qty 3, cost 100.00, charges 10.00, sell 1 + 1 + 1 | cost out 33.34, 33.33, 33.33; charge out 3.34, 3.33, 3.33; all zero after the last |
| M10 | Daily loss trip | M3 position marked at 2,100: open loss = 21,000 - (24,012.00 + 28.51) = Rs -3,040.51, under -3,000 | breaker trips; boundary cases -2,999.99 (no trip) and -3,000.00 and -3,000.01 checked against the code's rule (Q2) |
| M11 | New session day base (AC-29) | day 1 P#1 down to Rs 94,984; day 2 P#2 created before any trade | day allowance Rs 3,000 (base 1,00,000); week still includes P#1 |
| M12 | Funds check across sessions (AC-15) | P#2 holds Rs 1,00,000, P#1 resumed with Rs 40,000 | a Rs 90,000 buy refused; a Rs 30,000 buy books into P#1 only |
| M13 | Exit cap | hold 10, a pending exit of 4 | offered at most 6; a request for 7 capped or refused by the server |
| M14 | Double approve harm | two fills of M2 would be Rs 48,024 (48% of capital, near twice the 25% cap) | only one fill (D6a) |
| M15 | Unknown is never zero | no usable mark | P&L field absent with a reason; overview shows unknown, never Rs 0.00 |
| M16 | Display | any amount | rupee sign and 2 decimals everywhere; same figure on overview, positions, orders and the dialog; average shown = cost / qty rounded for display only |

Not tax figures: P&L uses weighted average cost with charges kept apart; tax uses FIFO. Screens and the runbook must say so.

## 6. Screen checks

| id | screen | check |
|---|---|---|
| S1 | Every screen (shell) | disclaimer visible; mode badge from the server field (unknown mode disables Approve); kill switch state pinned; alarms banner; times in IST |
| S2 | Connections | Kite status, "login required" after 06:00 IST, each data source age and `verified_on`, failed source reason |
| S3 | Ideas | Why, gate result, named blocking rule, data age, charges, net gain at target, total loss at stop; blocked ideas have no size; low-evidence label; "approximate" label on evidence built with current rates (O2) |
| S4 | Review dialog | figures only from the server; Approve enabled only after they show; expiry countdown from server time; refusal names rule; Approve disabled while entries are blocked by the kill switch, enabled for exits with the reason |
| S5 | Approvals queue | pending and near-expiry rows; expired rows not approvable; bounded polling |
| S6 | Orders | state per order (working, filled, cancelled, rejected, expired), filled qty, fill price, charges; cancelled by kill switch says so |
| S7 | Positions | qty, average (display only), mark with age, P&L or the reason it is unknown; Exit opens the review dialog (no one-click sell) |
| S8 | Overview | cash, day and week P&L, open risk; unknown figures show the reason |
| S9 | Kill switch panel | engage with optional reason (500-byte cap), typed-phrase release, count shown, 409 shown as still engaged |
| S10 | Errors and empty states | server down, slow (3 s), 503: each screen shows its own unknown state, no blank page, no raw error dump |
| S-DEMO | Demo mode | banner text exactly as AC-453 on every route; DEMO tag in every open dialog; scenario switch normal, slow, fail, stale, expire; unknown scenario falls back to normal and says so |

## 7. The owner's own walkthrough (plain words, step by step)

Do this only after section 1 is all ticked and the tester has signed off the T2 passes. Everything here is practice money; no real order can be placed. Keep a notebook (or a text file outside the project's `data/` folder) and write down, for each step: the time, what you saw, and "ok" or "odd". Anything odd: stop, take a screenshot, and tell the manager. Do not try to fix it yourself.

### Part A: today, before any real data (demo mode, about 20 minutes)
1. In a terminal, in the `web` folder, run `pnpm dev:demo` and open the address it prints.
2. Check that a "DEMO DATA" banner is at the top of every page, next to the disclaimer.
3. Open an idea and click Approve. It must say "Not approved. Demo only: nothing was sent or recorded."
4. Engage the kill switch with a reason; it should show engaged with your reason. Release it with the phrase it asks for. (In demo mode a page refresh forgets the switch; that is expected.)
5. Add `?demo=slow`, then `?demo=fail`, then `?demo=stale`, then `?demo=expire` to the address. Each time, buttons should wait, go grey or say "unknown"; nothing should claim success.
6. Write down any word that sounds like advice or a promise.

### Part B: the evening before (setup, about 30 minutes)
1. Check the runbook in `docs/` is the one for this version.
2. Store the Kite key and secret with `just set-secret` (you type them; nothing is shown).
3. With the server stopped, run `bazaar-cli paper-session list`. If there is no session, create P#1 with `bazaar-cli paper-session new`. It should say the starting cash is Rs 1,00,000 (from the config file, not typed).
4. Look at `config/risk.toml` with the manager's summary: Rs 25,000 per order, 1% risk, 3% daily loss, 6% weekly loss, at most 3 positions.

### Part C: the trading day
1. **Before 09:00.** Start the app with `just run`. It opens the browser. Check the disclaimer and the "PAPER" badge.
2. **Log in to Kite** from the Connections page. After coming back, Connections should show Kite connected and each data source with its age. Note any source that says failed.
3. **Ideas (after 09:15).** Open Ideas. For each idea you should see why it was picked, the result of the safety checks, how old the data is, estimated charges, the net gain if the target is reached and the total loss if the stop is hit. Some ideas will say "blocked" or "skip" with a reason; that is normal. Note one blocked idea and its reason.
4. **Check one idea by hand.** Take an allowed idea. Quantity x entry price must be at most Rs 25,000. The loss to the stop must be at most Rs 1,000. The net gain at target must be at least Rs 1,000. Use section 5 (M1, M5, M6) as the pattern.
5. **Propose.** Click Propose. The review box should show the stop, the rupee risk, the charges, any low-evidence warning and the disclaimer before Approve can be clicked. Write down those figures.
6. **Double-click test.** Click Approve twice quickly. Then open Orders: there must be one order only.
7. **After the fill.** Open Orders, Positions and Overview. Check: the order is filled at a price close to the quote (a small slippage, about 0.05%); cash dropped by the order value plus the buy charges; the position shows its quantity and its profit or loss with the price's age.
8. **Restart test.** Stop the app (Ctrl+C in the terminal), start it again with `just run`, log in to the app again. Position, cash and orders must be exactly as before.
9. **Expiry test.** Propose another idea and do nothing for more than 5 minutes. Approve must go grey; if you still manage to click it, it must say the approval expired.
10. **Kill switch test.** Click Engage on the kill switch. New ideas can no longer be approved, and the screen says why. Then open your position and click Exit: you must still be able to sell, and the box says why exits stay allowed. Approve the exit for part of the shares (for example half).
11. **Release.** Type the release phrase. The switch goes off. Any order the switch cancelled stays cancelled; to buy again you must propose again.
12. **Exit the rest.** Exit the remaining shares through the review box. Check: position gone, cash went up by the sale value less the sale charges (including the Rs 15.34 DP charge on a delivery sale), and the realised result matches the sum in section 5 (M4) within 1 paisa of the app's own figure.
13. **Stop alarm (if it happens).** If a price crosses a stop, an alarm appears and an exit is prepared. It must not sell until you click Approve.
14. **If you used MIS.** At 15:15 IST the app squares it off on its own. Check the order and the position.
15. **Next morning after 06:00.** Open the app before logging in to Kite. It must say "login required", and positions show no profit figure (only the reason) until fresh prices come in.

### Part D: the session switch (evening, server stopped, about 10 minutes)
1. With a position still open, run `bazaar-cli paper-session new`. It must refuse and tell you why and what to do next.
2. After you are flat (no positions, no working orders), run it again: P#2 opens with Rs 1,00,000. Then `resume 1`: P#1 shows exactly the cash and history it had.
3. While the server is running, try `paper-session new`: it must refuse because the server is running.

What to send the manager: your notebook lines marked "odd", screenshots, and the date. Agents will turn each into a bug record; you do not need to describe the cause.

## 8. What cannot be tested yet, and why (as of 2026-12-04)

| item | why not yet | unblocks it |
|---|---|---|
| Any real Kite step (login, quotes, history, margins) | Kite code slices 2-10 not merged; Kite app not created (O1) | slices 2-10, O1 |
| Ideas on real data, G01 evidence | O2 decision record not written; backtest and evidence slices 13-17 not built; 3 years of history short for walk-forward (O6) | O2 record, O6, slices 13-17 |
| G07 events and G05 sector rules | `events.toml` is a placeholder (O3); no sector map (O4) | O3, O4, slice 21 |
| Propose, approve, fill end to end | runtime still wires `ProdBase` and `UnavailableQuotes`: every propose is blocked until slice 33 | slices 18-33 and T2-1 to T2-3 |
| Exits, stop watch, positions screen | slices 30, 31, 38 not built | those slices |
| Paper session CLI, reconcile, data-dir lock | F10 slices 2c-9 not merged | F10 |
| Paper days that count toward readiness | needs M1 sign-off and the counting-day rule (O14, slice 32) | O14, slice 32 |
| Cooloff, losing streak, entries per day across sessions (F10 AC-41) | gate snapshot not built (deferred) | Part A slice 19-20 |
| Dates after 2026 | NSE 2027 holidays not yet published (O11) | O11 |
| risk.toml limits as final values | several keys still "owner to confirm" (O12) | O12 |
| Live trading, readiness report, mode switch | Track L (F14), out of scope | later plan |
| WebSocket ticker, auto mode, F&O, auto-exit, gate override UI | out of scope for M1 | - |
| Real fill behaviour (queue position, partial fills at the exchange) | paper fills are a model with fixed slippage; only live can show it | never in paper |
| Whether any strategy makes money | nothing in this plan shows a strategy is profitable; paper results are practice | paper days, then readiness review |

What can be tested today: demo mode (E20, S-DEMO, walkthrough Part A), the kill switch screens and routes (#196), and the merged F10 pieces (cost pools, replay, day and week P&L, charges) through their unit tests.

## 9. Sign-off rule

M1 (usable practice app) is signed off only when all of these hold, in this order:
1. Every readiness condition R1-R10 is ticked.
2. The tester has run T2-1, T2-2 and T2-3 (and the F10 T2) on fakes and temp databases and signed them off; every refusal test asserts which rule refused and every money test checks all fields that move; every scenario E1-E20 and drill D1-D12 has a passing test or a written "owner only" reason.
3. risk-guardian and quant-reviewer have approved every PR on their paths; no open critical or high finding.
4. The owner has completed walkthrough Parts B to D on at least one full NSE trading day with no "odd" line left unexplained, and has written "signed off" with the date on the board. Agents cannot sign for the owner.
5. Any fix that touches money, risk, execution, the kill switch or the ledger after sign-off reopens the affected T2 pass and the matching walkthrough steps.

Stop rules: any money mismatch (even 1 paisa against the app's own recomputation), any second fill from one click, any order without an approval, any P&L shown as a number when the price is unknown, or any route reachable without a session is an immediate fail; no partial sign-off.

## 10. Open questions found while writing (for the tech lead before T2)

| # | question |
|---|---|
| Q1 | Is the Rs 25,000 order cap checked at the quote price or the fill price after slippage? In M2 a 10 x 2,500 order would fill at Rs 25,012.50. |
| Q2 | Daily loss trip: at exactly -3% (Rs -3,000.00) or only below it? The test needs the exact boundary. |
| Q3 | Does the snapshot's `risk_inr` include estimated charges, and does the Rs 1,000 net-gain minimum include slippage? The dialog must say which. |
| Q4 | Who writes `LIVE-and-base-webapp-tests.md` scenario ids so they map to E1-E20 and D1-D12 here? Suggest the tester reuses these ids. |
