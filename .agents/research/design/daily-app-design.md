# Daily strategist in the app: screens, flow and the system behind it (architect, 2026-12-04)

Status: **design proposal for later planning** (owner request 2026-12-04). No code, config, plan, branch or ADR changed.
Not investment advice; the app is not SEBI-registered; nothing here is certain.
Builds on (and does not repeat):
- `.agents/research/strategies/daily-strategist.md` (cited **DS n**): the rules, wording, review order, gate table, phases P0-P8, questions Q-1..Q-9.
- `.agents/plans/LIVE-and-base-webapp.md` (cited **LIVE sN**): ideas route, propose, positions, exit route, stop watch, daily data refresh job, connections screen.
- `.agents/plans/F16-position-manager.md` (draft): minute-level tracking; this design narrows it (section 1.3, owner question O-A).
- Market data download and storage: `research/market-data/`. Live trading: `research/live/`. Not covered here.
Times in sketches (for example "09:30") are **examples**; real times come from `config/calendar.toml` and settings, never code.

## 1. The owner's day in one table

| Phase (from the market calendar) | What the app has already done | What the owner sees first | Owner decides | Time needed |
|---|---|---|---|---|
| **Evening** (after the close, once end-of-day data is in) | Data check, market mode, review of every open position, ideas scan, run saved (DS 1 steps 1-5) | Today page in "Evening review" form: 4 steps with counts | Each position: Hold / Sell / Raise stop (agree or keep holding); which ideas to plan for tomorrow; journal notes | about 10 min |
| **Morning** (before the open) | Re-check of the plan: ban list, events, kill switch, lockouts, overnight corporate actions; cancels what is now blocked | "Before the open": the plan for today, each line valid or cancelled with the reason | Nothing new; may cancel a planned line | 1-2 min |
| **Entry window** (from settings, DS Q-1) | For each planned line: fresh quote, in the entry zone, gate check, then an approval card | Approval cards with a 5-minute expiry (`execution.approval_ttl_secs`) | **Approve or skip** each card | a few min |
| **Market hours** | Watches only: stop crossed, daily loss limit, kill switch, stale prices; no new ideas | Positions with last price and its age; alerts | Nothing; may sell any position or press the kill switch at any time | glance |
| **Weekly** (first non-trading day) | Week report (DS 6.4) | "Weekly review ready" card on Today | Read, write lessons, mark the week reviewed | 15 min |
| **Monthly / quarterly** | Rebalance proposals, strategy health (DS 6.2) | "Monthly review ready" | Approve rebalance lines; strategy suspensions (DS Q-8) | 20 min |

Rule shown on the morning page: "Plan in the evening, act in the morning. Nothing new is suggested during the day."

### 1.1 Hold, sell and add: the decision on each position
Every open position gets **one proposal per evening** (DS 4.1, first match wins), and the owner answers it:

| App proposes | Owner can answer | What happens next |
|---|---|---|
| Hold | "Agree: hold" (or just leave it; silence = hold) | Nothing; logged as a hold decision with its reason |
| Sell at the next entry window (exit rule, time stop, results ahead, stock turned down) | "Agree: plan the sale" / "Keep holding" (short reason required, O-E) | Agree: a **sell line** in tomorrow's plan, approval at the window. Keep holding: logged as "you chose not to follow the rule", shown in the weekly review |
| Raise stop to X (only ever upward, G09) | "Agree" / "Keep current stop" | Agree: the position's stop level changes (audited); never lowered |
| Add more | Not offered in v1: the card says "Adding is off in your rules" (DS Q-3); if the owner turns it on later, an add line goes through the same plan, gate and approval | - |
| Sell part | Not in v1 (DS 4.1); later option (O-B) | - |

Independent of the proposal, every position has **"Sell now..."** at any time (LIVE s30 exit route: reduce-only, same review dialog and approval). Exits are never blocked by entry limits.

### 1.2 What the owner can never do from these screens
Place an order without the gate and approval; lower a stop; average down; edit `risk.toml` limits; turn on live trading. There is still no "place order" endpoint: planning creates **plan lines**, and only the entry-window driver turns a plan line into a pipeline proposal that the owner approves.

### 1.3 Reconciling with the F16 draft
F16 proposed minute-level "trader reads" with trim/add suggestions during the session. The daily strategist trades daily bars, so this design keeps **decisions in the evening** and makes market hours **alert-only** (stop crossed, loss limit, data down). Benefits: fewer whipsaw sells on 1-minute noise, and the plan still works when the Mac sleeps during the day. F16's settings screen and per-position stop styles fold into a later slice. Owner question O-A.

## 2. Screens (text sketches, light premium look of preview B)

Shell rules (owner rules and F13): the F13 shell with its permanent disclaimer on every screen; the slim kill-switch bar is the only pinned element; each section fits the desktop viewport; status is said in words, not by colour alone; the mode badge always shows PAPER (or LIVE later).
Navigation: **Today** (replaces Home) - Ideas - Positions - Journal - Reviews - Alerts (count) - Data. The existing `/` and `/ideas` routes keep their paths.

### 2.1 Today, evening form (the main screen)
```
+--------------------------------------------------------------------------------+
| Bazaar   Today  Ideas  Positions  Journal  Reviews  Alerts (1)  Data    PAPER  |
| Kill switch: off                                           [Stop all trading]  |
+--------------------------------------------------------------------------------+
| Thursday 4 December - Evening review          Data: complete, 4 Dec closing    |
| Market: Uptrend, normal swings. Mode: Normal. 3 strategies on.                 |
|                                                                                |
| Your evening steps (about 10 minutes)                                          |
|  1  Data check              done                                               |
|  2  Your positions (3)      2 hold, 1 sale proposed           [Review]         |
|  3  Ideas for tomorrow      2 ideas, 4 blocked                [Review]         |
|  4  Journal                 1 closed trade needs your note    [Write]          |
|  5  Plan saved              run 2026-12-04-1, made 18:42      [Details]        |
|                                                                                |
| Today (paper): -Rs 420   realised -Rs 610, open +Rs 190                         |
| Risk now: Rs 1,950 of your Rs 3,000 open-risk limit. Daily loss: Rs 610 of     |
| Rs 3,000.                                                                      |
|                                                     [Mark evening review done] |
+--------------------------------------------------------------------------------+
| Not investment advice. Bazaar is not SEBI-registered. Any trade can lose money.|
+--------------------------------------------------------------------------------+
```
When the evening run has not happened yet: "Evening plan not made yet: waiting for 4 Dec closing data (checked 17:10). Your positions are unchanged." When it was made late by catch-up: "Plan made this morning at 08:52 on 4 Dec closing data (your Mac was asleep last evening)."

### 2.2 Positions review (step 2): one card per position
```
+--------------------------------------------------------------------------------+
| INFY   20 shares   paper   strategy: trend_pullback v1.0          Day 4 of 15  |
| Bought 1 Dec at Rs 1,512.40.  Closed today at Rs 1,548.00 (4 Dec).             |
| Open profit: +Rs 712.  Stop: Rs 1,480.00.                                      |
| If the stop is hit: about Rs 650 below your buy price, plus charges.          |
|                                                                                |
| App's proposal: HOLD. None of your exit rules fired.                          |
|   Checked: stop not hit - exit rule (close below 50-day average Rs 1,495)      |
|   not met - 4 of 15 days used - no results before the next review - market     |
|   Normal.                                                                      |
|   What would change this: a close below Rs 1,495.                              |
|                                                                                |
| Your decision:  (o) Agree: hold      ( ) Plan a sale for tomorrow              |
| Add more: not offered (adding is off in your rules).        [Sell now...]      |
+--------------------------------------------------------------------------------+
| TATAPOWER  40 shares   paper   strategy: donchian_breakout v1.0                |
| App's proposal: SELL at tomorrow's entry window.                               |
|   Why: closed at Rs 412.10, below the exit line Rs 414.00 (the 10-day low).    |
|   Result if sold near today's close: about -Rs 380 after charges.              |
| Your decision:  [Agree: plan the sale]   [Keep holding - tell us why]          |
+--------------------------------------------------------------------------------+
```
Raise-stop cards read "App's proposal: RAISE STOP from Rs 1,480 to Rs 1,530 (stops only move up)" with [Agree] / [Keep current stop]. A card whose data is stale says "Unknown: price data for 4 Dec is missing. Check this position yourself." and offers no Hold.

### 2.3 Ideas for tomorrow (step 3), Blocked list and No-trade panel
```
+--------------------------------------------------------------------------------+
| Ideas to consider for Friday 5 December (from 4 Dec closing data)              |
| These are rule-based ideas, not advice. Planning one is not an order.          |
|                                                                                |
| 1  HDFCBANK  buy 14 shares   score 68 (similar to #2)   exploratory (paper)    |
|    Risk first: if wrong you could lose about Rs 820 incl. Rs 38 charges.       |
|    Entry zone Rs 1,702-1,716 until 5 Dec. Stop Rs 1,660. Exit: 10-day low.     |
|    Size limited by: 25% position cap.  [Why?]   [Plan for tomorrow]            |
| 2  ...                                                                         |
| Blocked (4)  - LT: results on 8 Dec (rule G07) - SBIN: would pass your         |
|   open-risk limit (G04b) - ...                                  [Show all]     |
+--------------------------------------------------------------------------------+
```
With zero ideas the panel is DS 2.3 word for word ("No trade today. Nothing met our rules...", counts that add up to the universe). The Why panel is DS 3.3. Planning is undoable until the window opens ([Remove from plan]).

### 2.4 Today, morning form ("Before the open")
```
+--------------------------------------------------------------------------------+
| Friday 5 December - Before the open      Entry window 09:30-10:30 (settings)   |
| Morning checks at 08:52: ban list fresh - no new events - kill switch off -    |
| no lockout - Kite: logged in.                                                  |
|                                                                                |
| Today's plan (made last evening on 4 Dec closing data)                         |
|  Sell  TATAPOWER  40 sh   valid      approval card at the window               |
|  Buy   HDFCBANK   14 sh   valid      zone Rs 1,702-1,716                       |
|  Buy   LT          6 sh   cancelled  results date added for 8 Dec (G07)        |
|                                                                                |
| Nothing new is suggested in the morning. Plan in the evening, act now.         |
+--------------------------------------------------------------------------------+
```
Kite not logged in: "Log in to Kite before the window, or planned buys expire unused. Planned sales stay until done." with the login button (LIVE s7).

### 2.5 Entry window: approval cards (uses the LIVE s36/s37 review dialog)
```
| Buy HDFCBANK 14 shares - price now Rs 1,709.50 (2 s old) - inside the zone     |
| Risk if the stop is hit: about Rs 730 incl. charges. Rules: all passed.        |
| Expires in 4:12.               [Review and approve]   [Skip today]             |
```
Outside the zone: "Price Rs 1,731 is above the zone. The app keeps checking until 10:30; then this idea ends unused." Missed approvals: "Not approved in time: nothing was bought." A planned **sale** is never dropped: if missed, it is offered again at the next window and an alert stays open until it is done or the owner removes it.

### 2.6 Today, market-hours form
```
| Market open - 11:05.  No new ideas during market hours.                        |
| Positions (prices every 5 s while this page is open; age shown)                |
|  INFY       Rs 1,553.20 (3 s)   stop Rs 1,480   Rs 73 above the stop           |
|  HDFCBANK   Rs 1,712.00 (3 s)   stop Rs 1,660   bought today                   |
| Alerts today: none.             Daily loss so far: Rs 0 of Rs 3,000            |
| The app only watches while your Mac is awake and the app is running.          |
```

### 2.7 Weekly review (Reviews tab, card on Today from the first non-trading day)
```
+--------------------------------------------------------------------------------+
| Week 1-5 December (paper)                                     not reviewed yet |
| Result: +Rs 1,240 realised, +Rs 190 open.  Trades closed: 3 (2 gains, 1 loss). |
| In R: +1.4R, -0.6R, +0.9R.  Charges paid: Rs 214.                              |
| Same week in a Nifty 50 index fund: about +0.8% (+Rs 800 on Rs 1,00,000).      |
| Rules: followed 11 of 12 proposals. Not followed: kept TATAPOWER after a sale  |
|   was proposed (your reason: "results next week"); result since: -Rs 140.     |
| Rules that fired: G07 x2, G04b x1.  Overrides used: 0.                         |
| Journal: 2 of 3 notes written.                                                 |
| Strategy health: donchian_breakout ok - trend_pullback ok -                    |
|   bollinger_reversion under watch (last 30 trades below zero after costs)      |
| One week is too short to judge a strategy. Past results are not a promise.     |
| Your lessons this week: [________________________________]  [Mark reviewed]   |
+--------------------------------------------------------------------------------+
```
Monthly review has the same shape plus rebalance lines and the strategy health table (DS 6.2); suspensions follow DS Q-8.

### 2.8 Journal
List (filter by week, strategy, "needs a note"); each closed trade: facts (immutable: dates, prices, shares, charges, P&L, R, strategy version, run id, the app's proposals over its life and the owner's answers) and the owner's fields: why I took it (pre-filled from the Why text, editable), followed the plan? (yes / partly / no), mistake tags (fixed list), how I felt (calm / unsure / rushed / fear of missing out), note (max 2000 characters). Plus a **day note** per trading date and the weekly lessons. "Keep holding" reasons and skipped approvals appear on the trade's timeline.

### 2.9 Alerts inbox
Newest first; each alert: severity word (Urgent / Needs action / Info), plain sentence, time, [Open] link, [Mark read]. Urgent ones also show as the existing alarms banner until resolved, not just read.

## 3. Journal and alerts (behaviour)

### 3.1 Journal
| Entry | Created by | When | Owner edits |
|---|---|---|---|
| Trade entry | system, on the closing fill of a position | at close (paper ledger) | why, followed plan, tags, feeling, note |
| Decision log line | system, each evening proposal + owner answer, each skipped or expired approval | as it happens | none (facts) |
| Day note | owner (optional), prompted in evening step 4 | any time that date | text |
| Weekly / monthly lessons | owner, on the review page | on "Mark reviewed" | text until the next week starts, then frozen |
Facts are immutable and come from the ledger and the run records (one P&L formula: the LIVE s20 snapshot). Owner text is plain text, escaped on display, capped (2000 chars), never sent anywhere. A note can be edited; the edit history is kept (audit).

### 3.2 Alerts
| Kind | Severity | Raised by | Example wording | Cleared when |
|---|---|---|---|---|
| Stop crossed | Urgent | stop watch (LIVE s31) or wake check | "INFY traded at or below your stop Rs 1,480 (low Rs 1,476 at 11:42). A sale is waiting for your approval." | sale done or owner keeps holding (reason) |
| Stop crossed while the Mac slept | Urgent | wake check (section 5.3) | "While your Mac was asleep, INFY traded below its stop (day low Rs 1,471). Check it now." | same |
| Daily / weekly loss lockout, kill switch, breaker | Urgent | gate / execution (existing `gate_alert`, alarms) | "Daily loss limit reached: no new buys today. Sales still allowed." | next session / release |
| Planned sale missed | Needs action | entry-window driver | "Planned sale of TATAPOWER was not approved. It will be offered again tomorrow." | sale done or removed |
| Approvals waiting | Needs action | entry-window driver | "2 approvals waiting; first expires in 3 min." | approved, skipped or expired |
| Data missing / Kite not logged in | Needs action | data jobs, morning check | "4 Dec closing data is missing, so no new ideas tonight. Positions reviewed on 3 Dec data." | data arrives |
| Evening plan ready / weekly review ready | Info | strategist jobs | "Evening plan ready: 1 sale proposed, 2 ideas." | page opened |
| Replay mismatch | Needs action | replay job | "The 2 Dec plan could not be reproduced exactly. The team should check it." | investigated |
Rules: one open alert per (kind, subject, trading date) (dedupe key); info alerts are batched into the Today page, never pushed; urgent alerts are never muted; at most N pushes per hour (config) to outside channels. Channels (owner question O-C): in-app always; browser notification from an open tab (works on `127.0.0.1`, a trusted origin; asks permission once); Telegram only if the owner approves, with minimal text ("Bazaar: 1 urgent alert. Open the app.") and no symbols, amounts or account details.

## 4. System behind it

### 4.1 Component view
```mermaid
flowchart LR
  subgraph server["bazaar-server (127.0.0.1, one process)"]
    SCHED["Scheduler (Clock + MarketCalendar, catch-up, job_runs)"]
    STRAT["strategist crate: market mode, evening run, position review, plan, reports, replay"]
    SCAN["scanner (F11)"]
    REG["regime (F7)"]
    STR["strategies (F8, manage hook)"]
    RISK["risk: DecisionGate (F6)"]
    EXEC["execution pipeline + approvals (F10)"]
    PAPER["paper executor + ledger"]
    WIN["entry-window driver (plan line -> proposal)"]
    WATCH["stop watch + quote poll (LIVE s18, s31)"]
    ALERT["alert service (dedupe, channels)"]
    API["REST /api/v1 (+ WS later)"]
  end
  DATA["data jobs (market-data plan)"]
  SQL[("SQLite: runs, plans, reviews, journal, alerts, job_runs")]
  PQ[("Parquet/DuckDB candles + frozen run inputs")]
  UI["Browser UI (Today, Positions, Journal, Reviews)"]
  TG["Telegram (optional, owner-approved)"]
  SCHED --> DATA --> PQ
  SCHED --> STRAT
  STRAT --> REG & STR & SCAN & RISK
  STRAT --> SQL
  STRAT -. reads .-> PQ
  SCHED --> WIN --> EXEC --> RISK
  EXEC --> PAPER
  WATCH --> ALERT
  STRAT --> ALERT --> SQL
  ALERT -.-> TG
  API --> SQL
  UI <--> API
```
- **New crate `strategist`** (needs an ADR: new crate and new edges, bz-architecture rule 7). Depends on `core`, `regime`, `strategies`, `scanner`, `risk` (pre-check only). Pure use cases over `core::ports`; it never depends on `store`, `execution` or `server`, and it **cannot place an order**: its outputs are run records, reviews and plan lines.
- **New ports in `core::ports`**: `RunRepo`, `PlanRepo`, `ReviewRepo`, `JournalRepo`, `AlertRepo`, `JobRunRepo` (if the data plan has not added it), `ClosedTradeSource` (from the ledger), `PositionSource` (LIVE s19/20 snapshot), `Notifier` (already listed in the crate map).
- **Server wiring**: the scheduler, the entry-window driver (turns a valid plan line into a pipeline proposal using the LIVE s26/s30 path, so the gate and approval are the same as for a manual proposal) and the alert channels live in `server` as composition-root concerns.

### 4.2 Main sequence: evening to morning
```mermaid
sequenceDiagram
  participant S as Scheduler
  participant D as Data jobs
  participant G as strategist
  participant DB as SQLite
  participant O as Owner (UI)
  participant W as Entry-window driver
  participant P as Pipeline + Gate
  S->>D: eod_import(D) due
  D-->>S: ok (data_status fresh)
  S->>G: evening_run(D) (job_runs key = D)
  G->>G: data check, market mode, review positions, scan, rank
  G->>DB: run record + reviews + ideas (one transaction)
  G->>DB: alert "evening plan ready"
  O->>DB: answers reviews, plans ideas (plan lines)
  S->>G: preopen_check(D+1)
  G->>DB: cancel blocked plan lines (reason, rule id)
  S->>W: entry window open (D+1)
  W->>P: propose(plan line) with fresh quote
  P-->>O: approval card (TTL)
  O->>P: approve / skip
  P->>DB: order, fill, ledger (existing F10)
```

## 5. Scheduled jobs on a Mac that sleeps

### 5.1 Strategist jobs (data jobs belong to the market-data plan; the scheduler core is shared, bz-architecture section 9)
| Job | Due when (calendar + config) | Key | Depends on | Missed-run policy (start or wake) |
|---|---|---|---|---|
| `evening_run` | after the close, once `eod_import(D)` succeeded | `(evening_run, D)` | data for D | run once for the **latest** closed date only; never for older dates (their ideas are stale). Shown as "made late" if it runs after midnight. If data never arrives: record `skipped_no_data`, review positions on the last good bar, No-trade panel says why |
| `preopen_check` | from config lead time before the session until the entry window opens | `(preopen_check, D)` | latest `evening_run` | catch up once if the window has not closed; if it ran without a fresh evening run, it says "plan is from {date}" |
| `entry_window` | inside the configured window on trading days | per plan line, state-driven | `preopen_check(D)` done | not caught up: if the Mac slept through the window, planned buys expire ("missed: Mac asleep"); planned sales roll to the next window and raise an alert |
| `wake_check` | on every wake detected during or after a session | `(wake_check, D, wake_at)` | quotes | compares each open position's stop with the day's low from a fresh quote (Kite quote carries the day OHLC); crossed = urgent alert. Never sells by itself |
| `plan_expiry` | every minute and on wake | n/a (state) | - | plan lines past `valid_until` -> expired, reason stored |
| `weekly_report` | first non-trading day after the week's last session | `(weekly_report, ISO week)` | last `evening_run` of the week | catch up once; computed from stored facts only, so it is reproducible |
| `monthly_review` | after the month's last session | `(monthly_review, yyyy-mm)` | same | catch up once; rebalance lines are proposals with their own validity |
| `replay_check` | after each `evening_run`, idle priority | `(replay_check, run_id)` | run saved | optional sample (config: every run or every Nth); mismatch = alert |
| `retention` | weekly | `(retention, week)` | - | deletes only frozen input files past the retention age; never runs, plans, reviews or journal |

### 5.2 Keeping the server available (owner question O-D)
The app cannot run while the Mac sleeps, so the design never depends on a timer firing:
1. **Catch-up always** (built in): at start and on wake, every job above computes "what is missing for which date" and runs it once.
2. **Start at login** (recommended, owner sets it up once): a macOS login item / `launchd` user agent with `RunAtLoad` and `KeepAlive` so the server is running whenever the owner is logged in. A HUMAN-ONLY setup step documented in the runbook (LIVE s40); agents never install it.
3. **Scheduled wake** (optional): `pmset repeat wakeorpoweron` allows **one** repeating wake and one sleep/shutdown event, and a second `pmset repeat` replaces the first ([pmset man page](https://keith.github.io/xcode-man-pages/pmset.1.html), [Apple discussions](https://discussions.apple.com/thread/254870819)); users report it not working on recent macOS releases ([Apple discussions, Tahoe 26.1](https://discussions-cn-prz.apple.com/thread/256191787)). So at most one wake a day, best placed before the open: it makes the missed evening run (catch-up on D-1 data) and the pre-open check happen before the window. Treat it as a convenience, never as the safety mechanism; the owner tests it on his Mac.

### 5.3 Wake handling
Wake is detected by the scheduler's clock gap (handbook section 9). On wake: mark quotes stale; reconnect the quote poll; run `wake_check` if a session was open during the sleep; re-run due jobs; send `resync` to the UI (or the UI refetches on visibility change until the WebSocket exists). The Today page shows "Your Mac was asleep from 11:02 to 14:40; stops were not watched in that time" with the wake check's result.

## 6. Storage, run record and replay

### 6.1 Store choice
Follows `project.md`: **SQLite** for all new app state (small, transactional, single writer, audit chain already there); **Parquet/DuckDB** only for bulk bar data, including the frozen inputs of each run. No new store.

| Table (new migration, names indicative) | Content | Write pattern | Read pattern |
|---|---|---|---|
| `job_runs` | per handbook schema (if the data plan has not added it) | insert-before-work, update status | scheduler, Data page |
| `strategist_runs` | run_id, kind (evening, monthly), as_of date, status, started/finished, git commit, config hashes (strategies, risk, charges, regime, calendar), data digest, frozen-input path, counts (scanned, blocked by market, events, data, gate, shown), output digest | one insert in the run's transaction, then immutable (status column only) | Today, Data, replay |
| `run_items` | run_id, kind (idea, blocked, review), canonical JSON payload (fields of DS 3.2, Why text), rule ids | inserted with the run; immutable | Ideas, Positions review, replay |
| `market_modes` | as_of, trend, vol, breakdown, mode, switchboard JSON, change condition, run_id | with the run | Today |
| `position_reviews` | review_id, position id, date, run_id, proposal, rule id, numbers (Decimal as text), owner answer, reason, answered_at | proposal with the run; answer as a single update guarded by `answered_at IS NULL` (version check) | Positions, Journal, weekly report |
| `plan_lines` | plan_id, side, symbol, qty, zone, stop, valid_until, source (idea id or review id), run_id, state (planned, cancelled, expired, proposed, done), reason, rule id, intent id | state machine, optimistic version, audited | Morning page, entry-window driver |
| `journal_entries`, `journal_day_notes`, `journal_edits` | owner text + links to trades and reviews | owner writes, edits appended | Journal, reports |
| `alerts` | id, kind, severity, subject, trading date, dedupe key (unique while open), text, created/read/resolved, pushed channels | insert-or-ignore on dedupe key | inbox, banner, pushes |
| `period_reports` | kind (week, month), period key, JSON payload, digest, lessons, reviewed_at | computed once, lessons updated | Reviews |
Money columns as decimal text (repo-wide rule); dates as IST trading dates; instants as UTC. Retention: everything in SQLite kept (small); frozen inputs kept for a configured period (proposal: 3 years, `config/strategist.toml` or a section in `strategies.toml`).

### 6.2 Run record and replay (DS 6.3)
- **Frozen inputs**: the evening run writes the exact closed bars it read (universe x look-back window, plus index bars, events and ban list it used) to `data/runs/<as_of>/<run_id>.parquet`, file mode 0600, and stores its SHA-256 in the run row. Size estimate: 200 symbols x 300 bars x about 50 bytes = about 3 MB raw, about 1 MB compressed; about 250 MB a year. This makes replay exact even after a later corporate-action re-adjustment of the candle store.
- **Canonical output**: ideas, blocked, reviews and Why texts are serialised in a fixed field order with Decimals as normalised strings; the output digest is SHA-256 of that.
- **Replay** = same code version (commit recorded; a different commit is reported as "code changed", not as a mismatch), same config hashes (configs are read from git at that commit or, simpler, a copy of the four config files is stored with the run, under 50 KB), same frozen inputs -> recompute -> compare digests; on mismatch show the first differing field. Entry points: `bazaar-cli replay <run_id>` (read-only, not HUMAN-ONLY) and the `replay_check` job; the UI shows the result, it does not start heavy work on request except through a single-flight job.
- **No look-ahead test**: change a bar after the as-of date in a fixture and show the earlier run's replay is unchanged.

## 7. API shapes (under `/api/v1`, session + CSRF, conventions of `bz-web-api` api-contract section 1)
Money as decimal strings, dates `YYYY-MM-DD` (IST trading date), instants UTC, every market-derived DTO carries `data_as_of`. Names are indicative; DTOs become generated TS types.

| Method + path | Request | Response (main fields) | Errors |
|---|---|---|---|
| `GET /today` | - | `TodayDto { trading_date, phase: pre_open/entry_window/session/after_close/closed_day, next_phase_at, server_time, data: { state, as_of, reasons[] }, market: MarketModeDto?, kill_switch, lockouts[], evening: { status: not_due/waiting_data/done/late/skipped_no_data, run_id?, made_at? }, counts: { reviews_open, ideas, plan_lines, approvals_waiting, open_positions, alerts_unread }, pnl_today?: { realised, open, as_of }, reviews_due[] , mac_slept?: { from, to, wake_check } }` | none (unknown parts are explicit `null` + reason) |
| `GET /market-mode?date=` | date default latest | `MarketModeDto { as_of, trend, volatility, breakdown, mode, strategies: [{ id, version, state: on/reduced/off, reason }], change_condition, run_id }` | `run_not_found` |
| `GET /runs?limit&cursor`, `GET /runs/{run_id}` | - | `RunDto { run_id, kind, as_of, status, made_at, late, commit, config_hashes, data_digest, counts, output_digest, replay: { status: not_checked/match/mismatch/code_changed, checked_at, first_diff? } }` | `run_not_found` |
| `GET /ideas?date=` | (LIVE s25, extended) | adds `run_id`, `planned: bool`, `no_trade: NoTradeDto?` (DS 2.3 counts) | as LIVE s25 |
| `GET /reviews/positions?date=` | date default latest | `{ items: PositionReviewDto[] }`: `{ review_id, position_id, symbol, qty, strategy, version, day_n, max_days, entry, last_close, stop, new_stop?, open_pnl, loss_if_stop, proposal: hold/sell_next_window/raise_stop/unknown, rule_id, checks[], why, change_condition, answer?, answered_at?, data_as_of }` | none |
| `POST /reviews/{review_id}/answer` | `{ answer: agree / keep_holding / keep_stop, reason? }` (reason required for keep_holding, max 500 chars) | updated `PositionReviewDto` (+ `plan_line?` when a sale was planned) | `review_not_found` 404, `already_answered` 409, `review_expired` 409 (a newer review exists), `reason_required` 422 |
| `GET /plan?date=` | date default next session | `{ items: PlanLineDto[] }`: `{ plan_id, side, symbol, qty, zone_low, zone_high, stop, valid_until, source, run_id, state, reason?, rule_id?, approval_id? }` | none |
| `POST /plan` | `{ idea_id }` | `PlanLineDto` (state planned) | `idea_not_found`, `idea_stale` (newer run), `already_planned` 409, `gate_precheck_failed` 422 with rule id |
| `DELETE /plan/{plan_id}` | - | `PlanLineDto` (state cancelled_by_owner) | `plan_not_found`, `plan_in_progress` 409 (already proposed) |
| `GET /alerts?state=open/unread&limit&cursor`, `POST /alerts/{id}/read` | - | `{ items: AlertDto[] , next_cursor }`: `{ id, kind, severity, text, subject?, link, created_at, read_at?, resolved_at? }` | `alert_not_found` |
| `GET /journal/trades`, `GET /journal/summary`, `PATCH /journal/trades/{id}` | as `bz-web-api` api-contract "Journal", plus `why`, `followed_plan`, `feeling`, `timeline[]` | | |
| `GET/PUT /journal/days/{date}` | `{ note }` (max 2000) | `DayNoteDto` | `validation_error` |
| `GET /reviews/periods?kind=week/month`, `GET /reviews/periods/{key}`, `POST /reviews/periods/{key}/lessons` | `{ lessons }` | `PeriodReportDto { key, from, to, pnl: { realised, open, charges }, trades, r_list[], index_comparison: { pct, rupees, source, as_of }?, rules_fired[], overrides, followed: { n, of, not_followed[] }, journal: { written, of }, strategy_health[], lessons?, reviewed_at? }` | `period_not_ready` 404 |
No route here places or approves an order: `POST /plan` and `POST /reviews/.../answer` only create or change plan lines; approvals stay on the existing `/approvals/{id}/decision`. WebSocket (later, `bz-web-api` section 4): add `alert` and `plan_update` message types; until then the UI polls `/today` and `/alerts` while the tab is visible (interval from `StatusDto`), and refetches on visibility change (covers wake).

## 8. Failure modes (each must have a test; refusal tests assert the rule, money tests all moving fields, known-pitfalls #5)
| Failure | Behaviour |
|---|---|
| Closing data missing or late | `evening_run` waits (status `waiting_data`); if it never arrives: no ideas, positions reviewed on the last good bar labelled with its date, cards with missing data say "Unknown, check yourself" and offer no Hold |
| Mac asleep in the evening | catch-up on wake or at the scheduled wake; run marked `late`; ideas whose entry zone `valid_until` has passed are not shown |
| Mac asleep through the entry window | buys expire with "missed: Mac asleep"; sales roll to the next window + Needs-action alert |
| Mac asleep in market hours | stops unwatched; `wake_check` on wake compares the day's low with each stop; urgent alert if crossed; the Today page states the unwatched span |
| Kite not logged in at the window | no fresh quote -> gate G15 refuses; buys expire, sales stay with alert "log in to Kite to sell" |
| Config changed between evening and morning | plan line stores the config hashes; `preopen_check` re-runs the gate pre-check with today's config; tighter limits cancel lines with the rule id; nothing is loosened silently |
| Overnight corporate action, ban, new results date | `preopen_check` cancels the line (price basis changed / G06 / G07) with reason |
| Evening run crashes midway | one SQLite transaction per run: nothing partial is visible; `running` row marked `abandoned` at start; re-run once |
| Double answer (two tabs, double click) | `already_answered` 409; plan creation idempotent per (source, date) |
| Stale review answered after a newer run | `review_expired` 409; the UI shows the newer proposal |
| Position closed by a stop sale while a review is open | review becomes `void` with reason; no orphan plan line |
| Replay mismatch | alert, run flagged; ideas stay visible but the run's detail page says "could not be reproduced"; a quant-reviewer task is opened by the manager |
| Alert flood (feed flapping) | dedupe key + per-hour push cap; info alerts never pushed |
| Telegram unreachable or slow | outbound timeout, bounded retry, then recorded as not delivered; in-app unaffected; never blocks a job |
| Clock jump / timezone change on the Mac | all logic through `Clock` in IST; a jump is treated as a wake |
| Disk full writing frozen inputs | run fails closed (no ideas, alert); positions still reviewed and shown from memory with "plan not saved" |

## 9. Non-functional targets (all numbers configurable; proposals)
| Target | Value | How verified |
|---|---|---|
| Evening run (universe 200, 3 strategies) | < 60 s end to end (project scan target) | timed fixture test in the full matrix |
| `GET /today` | p95 < 100 ms locally | in-process router test with a seeded store |
| Catch-up starts after wake | < 60 s (one scheduler tick after the gap) | FakeClock test: jump across a session |
| Replay | byte-identical output digest; < 2x the run time | replay test per run kind |
| Urgent alert visible in an open tab | within one poll interval (default 10 s) of detection | UI test with fake timers |
| Storage growth | < 300 MB a year incl. frozen inputs | estimate check in the retention test |
| Determinism | same inputs + config + commit -> same output | property test over fixtures |
| Wording | every Why/review/no-trade text free of the DS 3.3 forbidden words | snapshot tests |

## 10. Security and trust boundaries
- Boundary 1, browser to server: every new route needs the session and CSRF (non-GET); bodies reject unknown fields; text fields capped (reason 500, notes 2000) and escaped on display; ids are UUIDs looked up, never interpolated.
- Boundary 2, server to outside: only the existing Kite read client (quotes) and, if approved, Telegram (`api.telegram.org` only, host allowlist, TLS, timeout, token via `SecretStore`, never logged). Telegram text carries no symbols, amounts or account data.
- Sensitive data: positions, P&L and journal text are personal financial data: SQLite and frozen input files under the data dir with 0600/0700; no export route in this design.
- Authz model: single user; but **safety paths** (`/reviews/.../answer`, `/plan`, entry-window driver, alert severity rules) are reviewed by risk-guardian; no route here can place, approve or size an order; planning cannot loosen any limit; "keep holding" cannot change a stop.
- Disclaimer and wording: the shell disclaimer stays; plain wording rules of DS 3.3 apply to every new text, including alerts and reports; "score", never "chance".

## 11. What exists versus the gaps (codemap and plans, 2026-12-04)
| Need | Exists / planned elsewhere | Gap for this design |
|---|---|---|
| Shell, disclaimer, Home, Ideas page (mocked) | F13 (`web/src/app`, `features/ideas`), demo screens (LIVE s45) | Today page with phases; nav items Positions, Journal, Reviews, Alerts, Data |
| Kill switch, alarms, approvals routes and UI | built (`/killswitch`, `/alarms`, `/approvals`), LIVE s34-37 | none; reuse |
| Regime, strategies with `manage`, scanner, gate, backtest | F7, F8 (review), F11 (no route), F6, F9 | market mode + switchboard layer (DS 2), position review rules (DS 4.1) |
| Ideas route, propose, positions, exit route, stop watch, quote poll, daily data job | LIVE s18, s19-20, s25, s26, s29-31, s22 (planned) | entry-window driver over plan lines; wake check |
| Scheduler + `job_runs` | handbook design only; no migration (0001-0010 have none) | build once (shared with the data plan) |
| Run record, replay | none | `strategist_runs`, `run_items`, frozen inputs, `bazaar-cli replay` |
| Plan lines (evening -> morning) | none | table, state machine, routes, pre-open check |
| Journal | API contract in `bz-web-api`; paper ledger and P&L (F10 S10) | tables, auto entries, day notes, UI |
| Alerts inbox and channels | alarms (system), `gate_alert` design | `alerts` table, dedupe, inbox route and UI, browser notifications, Telegram (if approved) |
| Weekly / monthly reports, strategy health | none (DS 6.4, P4-P5) | report job, tables, Reviews page |
| Owner settings (F16) | draft | later, after the alert-only day is in use |

## 12. Phased slices (rough sizes; the tech lead finalises; each under the 400-line cap; RG = risk-guardian, QR = quant-reviewer)
| # | Slice | Area | Size (lines) | Depends on | Reviews |
|---|---|---|---|---|---|
| D0 | Strategist spec addendum (market-strategist): position review catalogue with wording, plan line rules, alert wording; ADR for the `strategist` crate and the plan-line model | docs | S | owner answers O-A, O-B | QR, RG |
| D1 | `core` contracts: RunRecord, MarketMode, PositionReview, PlanLine, Alert types and the new ports | core | ~300 | D0 | RG |
| D2 | Scheduler core + `job_runs` + wake detection (skip if the data plan builds it) | server, store | ~380 | - | code |
| D3 | `strategist` crate: market mode + switchboard (pure) | strategist | ~300 | D1, F7 | QR |
| D4 | Position review rules DS 4.1 (pure, one test per row) | strategist | ~380 | D1, F8 manage | QR, RG |
| D5 | Evening run use case: data check, mode, review, scan, canonical output, digests | strategist | ~380 | D3, D4, LIVE s23-24 | QR |
| D6 | Run store: migration, repos, frozen inputs writer | store | ~380 | D1, D5 | code |
| D7 | Replay: `bazaar-cli replay`, `replay_check` job, no-look-ahead test | cli, strategist | ~300 | D6 | QR |
| D8 | Plan lines: migration, state machine, pre-open check job, expiry | store, strategist | ~380 | D6, LIVE s21 | RG |
| D9 | Entry-window driver: plan line -> propose (LIVE s26/s30 path), missed-sale roll-over, `wake_check` | server | ~380 | D8, LIVE s18, s26, s30, s31 | RG |
| D10a | API: `/today`, `/market-mode`, `/runs` | server | ~350 | D5, D6 | code |
| D10b | API: `/reviews/positions`, answer, `/plan` | server | ~380 | D8 | RG |
| D11 | Alerts: table, dedupe, inbox routes, wiring from jobs and stop watch | store, server | ~380 | D2, LIVE s31 | RG |
| D12 | Journal: tables, auto entries from closed trades, day notes, routes | store, server | ~380 | LIVE S10, D10b | code |
| D13 | Weekly/monthly reports: compute job, table, routes, index comparison | strategist, server | ~380 | D12 | QR |
| U1 | UI Today (four phase forms) + nav | web | ~380 | D10a, F13 | code |
| U2 | UI position review cards + plan list + morning page | web | ~380 | D10b, U1 | RG |
| U3 | UI alerts inbox + browser notifications | web | ~300 | D11 | code |
| U4 | UI journal | web | ~380 | D12 | code |
| U5 | UI reviews (week, month) | web | ~350 | D13 | code |
| D14 | Telegram notifier (only if O-C = c) + ADR + SecretStore name | server | ~250 | D11 | security, RG |
| T2 | Feature test pass with FakeClock day scripts: normal day, Mac asleep evening, asleep through window, asleep in session with a stop crossed, holiday, config tightened overnight | tester | - | all | - |
Order: D0 -> D1 -> (D2, D3, D4 in parallel) -> D5 -> D6 -> (D7, D8, D10a) -> (D9, D10b, D11) -> D12 -> D13; UI slices follow their API slice. Roughly 20 slices, about 6,500 lines with tests; runs after LIVE Track A reaches M1 (real data, propose, positions, exit) because D5, D9 and D12 sit on it. DS phases map: P1 = D1-D7 + D10a + U1; P2 = ideas wiring (LIVE s25/s35) + No-trade panel in U1; P3 = D4, D8-D10b, U2; P4 = D12, D13, U4, U5; alerts (D11, U3, D14) are new here.

## 13. Questions for the owner (plain words; recommendation in bold). DS Q-1..Q-9 stay open and are not repeated.
- **O-A. During market hours, should the app make suggestions or only alert?** (a) Only alerts (stop crossed, loss limit, data down); decisions are made in the evening on closing prices. (b) Also suggestions every 15 minutes (the earlier F16 draft). **Recommend (a)**: our strategies use daily prices, mid-day suggestions cause hasty sales on noise, and (a) still works when your Mac sleeps.
- **O-B. Which choices should each position card offer at first?** (a) Hold, Sell, Raise stop; "Add" shown as off. (b) Also "Sell half at the first target". (c) Also "Add to a winner" under strict rules. **Recommend (a)** until about 50 closed paper trades show how the basic rules behave (matches DS Q-3).
- **O-C. How should urgent alerts reach you?** (a) Only inside the app. (b) Also Mac notifications from the open browser tab. (c) Also Telegram on your phone, with a short text that names no shares or amounts. **Recommend (b) now, (c) later** if you often step away during market hours; (c) needs your approval and a bot token you set yourself.
- **O-D. How should the app be running when needed?** (a) Only when you open it; it catches up. (b) Start automatically when you log in to the Mac. (c) (b) plus a scheduled wake before the open (may not work on every macOS version). **Recommend (b)**; try (c) only if the Mac is often asleep in the evening.
- **O-E. If you keep holding after the app proposed a sale?** (a) Just record it. (b) Ask for a short reason and show it in the weekly review with what happened next. **Recommend (b)**: it is the most useful lesson in the journal.
- **O-F. When is your usual evening review?** (a) Soon after the close. (b) Later in the evening, after the exchange's end-of-day files are out. (c) Next morning before the open. **Recommend (b)**, with (c) as the automatic fallback; the answer sets when the "plan ready" alert fires.
- **O-G. If the weekly review is not done?** (a) A reminder on Today until it is done. (b) Also pause new buys until it is done (a tightening). **Recommend (a)** to start; switch to (b) if reviews get skipped.

## 14. Decisions to record when this is planned (ADRs, not written yet)
1. New `strategist` crate and its allowed edges (core, regime, strategies, scanner, risk; never store, execution, server).
2. Plan lines as the only bridge from evening advice to morning orders (no order and no approval is created in the evening).
3. Frozen run inputs in Parquet plus stored config copies as the replay basis, with retention.
4. Market hours are alert-only (if O-A = a), narrowing F16.
5. Telegram as an outbound notifier (only if O-C = c): host allowlist, minimal text, secret handling.
