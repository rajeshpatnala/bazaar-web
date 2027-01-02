# Bazaar roadmap

This is the only roadmap. The manager keeps it up to date after each merge.

> **APPROVED BY THE OWNER (2026-11-27 IST); shipped with the kit upgrade of 2026-11-27.** Changes in this draft: (1) the UI lane moves earlier and
> builds the screens on labelled demo data while the Kite and wiring work continues (new slice 45; slices 35-38 split
> into part a on demo data and part b on real routes); (2) kit fixes marked done and Wave 1 marked partly shipped;
> (3) the "controls that must be disabled" checklist becomes acceptance criteria, written out for slices 36, 37 and 43;
> (4) install the upgraded kit before O10; (5) one Rust lane plus the UI lane at a time (ENDED 2026-11-29: no cap on agents; one heavy build at a time through the build queue); (6) a research lane outside
> the app for backtests on downloaded NSE history (never paper evidence). The manager keeps it current from here.

## Update 2026-12-24 (tech lead, merged up to #430; newest, overrides everything below)
- **Merged since 12-17:** S10 3i (#394; 3h2 deferred after M1, Q328), 4c (#389), 5a1 (#393), 5a1t (#404), 5a2 (#405), 5a2r (#408), 5a3a (#411), 5a3b1 (#412), 5a3b (#413), 7 data-folder lock (#414); data 11b command (#390); wiring 1 idea store (#388); evidence 14c+14d (#396), 16a2 (#392), 16b1 (#401), 15c1 (#417), 15c2 (#419), 16b2a (#422), 16b2b (#424), 16b2 seal (#425). #369 merged.
- **Open PRs:** #427, #428, #429 (dependency bumps; wait for code and security review, then tech-lead approval).
- **Next:** S10 5a3c (in progress; code-reviewer sign of the tests list missing), then 5a3c2, 5a3d, 5a3e, 5b, 6, BAD; data 9 (slice-ready, tests first now), then 12 (detailed 2026-12-24); wiring 19a/19b after 5a3c2 (same dev-execution developer); evidence 16b1k, 16b1t, 16b3 report, 15b1, 15b2, 17b. Board: `.agents/paper-board.md`.

## Update 2026-12-16 (tech lead, from merged PRs up to #368 and git log; superseded by 2026-12-24)
- **Owner kept the bar:** 40 counting paper days (plus 50 closed trades for live readiness, Part C). Fast plan bundle (Q194, 2026-12-10) stands: 22, 32, 39, 48, S10-8, S10-9 deferred until after M1; **counting days start only after 32 lands**, so M1c moves with it.
- **Merged since 12-05 (by branch):** Kite and data 3a-3c, 4/4c/4b, 5, 6a/6, 7/7b, 8a/8b, 9a/9a1/9a1h/9a2/9b0/9b, 10a1-10a/10b1/10b4/10b/10b2a/10b2b/10b3/10b5 (#367), 11a1/11a2/11b0a/11b0d/11b0e/11b0b/11b0 (#354); contracts 0a/0a2/0c/0b; kill switch 43a/43c/43b; idempotency 27a, 27b1, 27b2a-c, 27b2, 27b3; UI 35a1/35a2, 45a-45e, browser check 50 and fixes 51. S10: 2a-2e, 3c, 3d, 3e, 3a, 3g. Evidence (F9E): 13a, 13b, 14a, 14b, 15a1-15a6, 15a4a, 15b0, 15b0a-d, 17a, 17a2.
- **Open PR (then):** #369 (9b2 refresh guards); merged 2026-12-16.
- **Correction 2026-12-17 (tech lead):** since this update merged: S10 3f (#371), 3b (#373), 4a (#384), 4b (#386); data 9a3 (#372), 9b2 (#369); evidence 15a (#370), 15b0e (#379), 17a3 (#380); wiring 0 (#378). New S10 rows: 4c (pre-open no-latch, RISK-384-1, code on branch, tests-first) and 3h (read-bound room and CNC recovery, owner question on the split pending).
- **Left before M1 (~50 PRs):** S10 4c, 5a, 5b, 6, 7, 3h, BAD + combined T2 (S10 and data parts); data 9, 11b, 12; evidence 14c, 14d, 15b1, 15b2, 16a, 16a2, 16b1, 16b2, 17b1, 17b2 (17c1/17c2 if P6/P8 need them); wiring 1, 18a/b, 19a/b, 20, 21a/b, 23, 24a/b, 25, 26a/b, 27b4, 28a/b, 29a/b, 30a/b, 31a/b, 41a/b, then 33; UI 35b, 36a/b, 37a/b, 38a/b; runbook 40; whole-app T2.
- **After M1, before the first counting day:** 22 (daily refresh) and 32 (trading-day health record, O14), T2-3 signed.
- **Owner inputs still open:** O1 Kite app (board item still unticked: needed for every real-data step), O3 events rows (events.toml is a placeholder; blocks 21a), O4 sector map (21b), O5 universe confirm (watchlists.toml has only an owner row from 2026-11-18; 23), O8 square-off alarm seconds (18a), O11 2027 holidays (calendar covers 2026 only: no 2027 day can be a trading day; due 2026-12-20), O14 counting-day rule (32); human checks before first real use: O13, O16, O17, O18. Closed: O2 (B), O6, O7, O9 (Rs 1,00,000), O10 (#200), O12 (2026-12-06), O15, O1b.
- **Realistic dates:** M1 about 2027-01-22 (range 01-12 to 02-05; the wiring chain 0 -> 1 -> 19 -> 20 -> 21 -> 24 -> 25 -> 26 -> 27b4 -> 30 -> 31 -> 33 is serial, live-path, tests-first). First counting day about 2027-02-01 (after 22, 32, T2-3). 40 counting days about 2027-03-31 at the earliest; plan for mid-April 2027 (lost days from alarms or stale data do not count).

## Update 2026-12-05 (superseded by 2026-12-16)
Merged since: UI slice 45 complete (45a-45e, last PR 239; T2 pending); S10 2a (#217, #218), 2b part (#222); 2b2 is PR 240 (check it merged). Next Rust: S10 2b3-2e (need checklists), then 3-9. Next UI: 44 and 45 browser checks in T2, then 35a-38a. Data (3-12, 22), evidence (13-17) and wiring (0, 1, 18-33, 41, 43) not started. O11 (2027 holidays) is due 2026-12-20. Estimates below not refreshed.

## At a glance (2026-11-30, develop b14290e)

**Goal:** a usable paper-trading web app first; live trading later, planned separately.

**Merged from the current plan:** slice 2 (Kite client base), slice 42 (stored kill reason), slice 34 parts 1-3 (kill switch UI, alarms banner #205), slice 44 a and b1-b3 (#208, #210, #211, #212; T2 pending), risk-config ceiling tests (#207).
S10: slice 1 (#182) and slice 0 (0a parts 1 and 2, 0b: #185, #201, #202) done. Owner action for the human-only rules done (#200). Kit upgrades 2-4 installed (#199, #214, #215; paper-first priority).

1. Done 2026-11-28: upgraded kit installed (PR 199, 39eb178). O10 can now be applied. (The one-building-agent rule was retired 2026-11-29: agents work in parallel and the build queue runs one heavy build at a time.)

**Done outside the repo (2026-11-26):** kit fixes 1-3 plus 4, 5, 7, 8, 12 and the second round (acceptance criteria
instead of developer checklists; fewer Rust builds, one heavy build at a time). Upgraded kit zip and `CHANGES.md` are in
the project files (`kit-upgrade-2026-11-26/`). Deferred: 9 (owner, after the next feature is measured), 6, 10, 11, 13, 14, 15.
Third round (2026-11-27): smaller agent context (split codemap with `just codemap find`, `just section` for this file,
whole reads of big notes blocked). Item 6 of the context audit (delta-only repeat reviews) waits for the next feature.

**Lanes (agreed 2026-11-26):** one Rust lane plus the UI lane at a time. The Rust lane takes the S10 rows first, then
data, evidence and wiring rows in dependency order. The UI lane touches only `web/**`, so its gate skips cargo.

**Next:**
1. Rust lane: S10-2a (session events schema) is ready to dispatch (2026-11-30); then 2b, 2c, 2d to the same developer, then S10-3 (re-split first, it grows with the line-cap rule P17) and the other S10 rows in order (Part B).
2. UI lane: slice 44 T2 (real-browser pass for RISK-194-4 / AC44b-2), then slice 45 (demo data) and slices 35a-38a (screens on demo data).
   SEC-208-1 log fix (Rust, small) waits for a free Rust lane slot.
3. Before S10-4 is dispatched: a bound for the all-sessions P&L read (SEC-202-1). The day-base wording is settled (keep P1, owner 2026-11-28).
4. Slices 41, 43 and 44 must be done before slice 33 (switch-on to real data and real checks).
5. Research lane (owner-run, outside the app): NSE daily history for 5 stocks in Parquet, sample backtests, DuckDB queries.

**Wanted, after the screens run on real data:** BZ-520, the Tarang-style "Live" screen (Part D; not scheduled yet).

**Biggest open owner decision:** O2, what evidence a strategy needs before a paper trade is allowed.

**Milestones:** M0 buildable without a Kite app -> M0u every screen usable on demo data -> M1a ideas on real data, read-only -> M1 usable paper app -> M1c paper days count.

**Reading this file:** Part A is the plan as written on 2026-11-25 with later rows added; its summary text,
estimate and PR totals are the original figures. The status columns and the sections above are newer. Part B is S10. Part C is live trading. Part D is the backlog.

## Feature status (2026-12-16; "T2" = once-per-feature test pass; source: board, board archive, git log)

| feature | status | T2 | still open |
|---|---|---|---|
| F1 workspace setup | done | signed off 2026-11-20 | - |
| F2 market data foundation (offline) | done | signed off 2026-11-20, with gaps | check which listed test gaps remain |
| F3 real market data (Kite, NSE archives) | in progress: Kite client, limiter, retry, secrets, set-secret, login, callback, quotes, margins, instrument refresh core, candle fetch and its CLI (10b5), bhavcopy parse and store merged | not yet (combined T2, data part) | 9b2 (#369), 9a3, 9 CLI, 11b CLI, 12 ban list; 22 after M1 |
| F4 candles and indicators | done | signed off | listed follow-ups |
| F5 options maths | done | signed off 2026-11-20 | - |
| F6 risk checks | done | signed off | owner questions; risk.toml review |
| F7 market regime | done | signed off 2026-11-20 | gaps carried forward |
| F8 strategies | done as code | signed off 2026-11-20 | no accepted evidence yet (O2, slices 13-17) |
| F9 backtest and costs (+ F9E evidence) | F9 done; F9E evidence in progress: 13a, 13b, 14a, 14b, 15a1-15a6, 15b0a-d, 17a merged | F9 signed off 2026-11-24; F9E not yet | F9E 15a, 14c, 14d, 15b0e, 15b1-2, 16a-16b2, 17a3, 17b1-2 |
| F10 orders and paper account | in progress: S10 0, 1, 2a-2e, 3a-3g, 4a, 4b merged (12-17) | interim only (slices 0-8) | S10 4c, 5a, 5b, 6, 7, 3h, BAD; combined T2 S10 part |
| F11 scanner | done on test data | signed off 2026-11-24 | real data and server link (slices 23, 24a/b) |
| F12 candle store | done | signed off 2026-11-21 | listed follow-ups |
| F13 server and screens | in progress: kill switch 34/42/43/44, demo 45, ideas and overview on demo 35a, idempotent decisions 27a-27b3, Kite routes 7/7b merged; browser check 50 + fixes 51 | pending | wiring 0, 1, 18-21, 23-31, 41, 33; UI 35b-38b; runbook 40 |
| F14 live trading | not started | - | Part C |
| F15 AI chat panel | idea, not scheduled | - | Part D |

**Count (2026-12-16):** of F1-F13, 10 have a T2 sign-off; F3, F10 and F13 do not, nor F9E. This does not mean the app is usable: see milestone M1.
**Current plan progress (2026-12-16):** Part A: 14 done (2-8, 10, 13, 34, 42, 43, 44, 45), 8 partly done (0, 9, 11, 14, 15, 17, 27, 35), 4 deferred after M1 (22, 32, 39, 48), the rest not started. Part B (S10): 0, 1, 2 (2a-2e) done, 3 partly (3a, 3c-3e, 3g; 3f, 3b left), 4-7 and BAD not started, 8-9 deferred. Each slice row has a status; "not started" means nothing merged.

---

## Part A: current plan (paper web app)


Size: L   Estimate: Track A ~19M tokens (16-23M), 55 PRs; Track L ~3.5M separate   Status: in progress (see the status column under Slices; plan refreshed 2026-11-25)   Owner: tech-lead
Checked against develop `da05a12`. Slice numbers 0-40 are new (the 2026-11-24 numbers are void). `S10-n` = row n of Part B (not copied here).

### Summary
- **Today no paper entry can pass the gate**, even with Kite connected:
  - G01 evidence: every `charges.toml` rate set starts 2026-11-20 and backtests are strict; as-of lot/tick (TS-F9-2) is unbuilt; the scanner uses per-instrument evidence while `backtest.toml` counts pooled trades; 3 years of daily history is less than walk-forward needs (about 5); the pipeline has no override path.
  - G07: `events.toml` is a placeholder, so results and policy days are Unknown and block. G05: no sector map or return series source.
  - Runtime wires `UnavailableQuotes` and `ProdBase` (all gate inputs Unknown); no ticks reach the driver.
- **A bought CNC position cannot be closed:** no exit route, no stop order or stop watch; only MIS is squared off. Without exits there are no closed trades and no readiness.
- **Already built (dropped):** BZ-204, 207, 205, 511, 521, F9 charges, F11 scanner, F12 candle stores, kill-switch, alarms and approvals list/decide routes, static UI serving, OpenAPI drift CI.
- **Not built:** all Kite code, `set-secret` CLI command (the `just` recipe fails today), BZ-104, BZ-105, any server-to-scanner link, propose/ideas/orders/overview/positions routes. `web/` has only `/` and `/ideas` on mocked, provisional endpoints.
- **First wave (3 worktrees):** S10-0 (dev-execution), slice 2 (dev-data), slice 34 (dev-ui, once O15 is answered). No other owner input is needed for them.
- **Most urgent owner decision:** O2 (evidence). It blocks slice 0 and so the ideas path.

### Goal
M1: on real data in paper mode the owner can log in to Kite, load data, build evidence, scan, see ideas, propose, approve or reject, get a paper fill, see positions and P&L, exit, restart with state kept, and use the kill switch.

### Acceptance criteria
- A1 Given a logged-in session and loaded data, when a scan runs, then each idea shows Why, gate result and data age; after 06:00 IST expiry the UI says "login required".
- A2 Given an idea with passing inputs, when the owner proposes and approves it, then the gate re-runs with a fresh quote, one paper fill happens, orders, positions and P&L show it, it survives restart and the audit chain verifies.
- A3 Given any gate input Unknown or stale (quote, ban list, events, evidence, sector, margin, snapshot), then the idea is blocked and unsized, naming the rule.
- A4 Given an open position, when the owner approves its exit, then a reduce-only order fills, never above held less pending exits, and no entry-only rule blocks it.
- A5 No route places an order; every route except `/healthz`, `/auth`, `/api/v1/kite/callback` needs a session; OpenAPI drift is green.

### Out of scope
WebSocket ticker, auto mode, F&O orders, auto-exit without approval, F16 position manager (~3M draft, after M1), gate override UI, session switching in the UI, readiness report (Track L), release promotion.

### Design notes
- Propose takes only an idea id and an Idempotency-Key. Price, quantity, stop and zone come from the persisted recommendation snapshot (slices 0, 1); the client never sends them. `POST /api/v1/approvals/{id}/decision` stays the only fill trigger.
- Wiring logic lives in new modules; `server/src/runtime.rs` has one writer at a time and gets thin calls. Slice 24 gives the read-only scan real inputs; the order pipeline keeps `ProdBase` (all Unknown, every propose blocked) until slice 33 switches it on.
- Production fill stays impossible until slice 33, which needs all S10 rows merged and the S10 T2 signed off.
- Feed equities only (RISK-152-5: gate cost prices everything as NSE equity).
- Deferred items landing here: RISK-142-2 (18), RISK-144-2 (28), CR-183-4 (27), RISK-144-4 (33), TS-F9-2 (13), RISK-162-7 (25), RISK-152-5 (24), SEC-130-2 (34), cross-session P&L (20), RISK-179-1 (S10-4). Pipeline shutdown drain: defer: F14 L0 (S10-6 reconcile covers paper restart).

### Slices
One row per branch `feat/LIVE-s<n>-<slug>`. Est. lines include tests and are targets under 400 raw changed lines: at 400, stop, open what is done, tell the manager. O-ids in "depends on" are owner inputs that must be answered before dispatch. Every slice: Verify T0+T1. Checklist "RG" = `just docs "risk-guardian PR checklist"`; KP = `.agents/known-pitfalls.md` items.

| slice | status | developer type | scope (files owned) | depends on | order | est. lines | live path | failure modes | checklists | reject if |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PARTLY (12-16): 0a, 0a2, 0c, 0b merged; 0 (proposal contract, repo port) left | dev-execution | contracts only: core `RecommendationSnapshot` (idea id, strategy id, symbol, side, entry, zone, stop, target, qty, charges, risk_inr, low_evidence, regime, why, scan as_of), repo port, evidence contract and idea-id formula | O2, O7, quant and risk ruling on pooled evidence | A1 | ~280 | no | contract only; every unknowable field is explicit Unknown, never zero; idea id changes when price, qty or stop change | bz-core: Done checklist; bz-execution: Done checklist; KP 3,4 | f64 money; a proposal contract carrying client price or qty; evidence usable without sample size, dates and cost basis |
| 1 | NOT STARTED | dev-execution | snapshot migration and `store` repo, link intent to snapshot | 0, S10-2 | A2 | ~300 | no | insert fails: no intent created; snapshot immutable; unreadable row = error | bz-core: Done checklist; KP 1,2,8 | snapshot can be updated; intent saved without its snapshot; unbounded list read |
| 2 | DONE (#186) | dev-data | BZ-405a `data/src/kite/{mod,client,error}.rs` on `config/data.toml [kite]` | - | D1 | ~380 | no | timeout, non-2xx, oversize body, bad JSON = typed error; 403 token = LoginRequired; host allowlist, redirects off | bz-market-data: Checklist; bz-security: Checklist (done means); KP 1,2 | a host outside the allowlist or a redirect is followed; a call without timeout or body cap; token or secret in Debug or error text |
| 3 | DONE (3a, 3b, 3c) | dev-data | BZ-405b rate limiter and bounded retry for GET only | 2 | D2 | ~250 | no | 429 and 5xx back off then error; queue bounded, then refuse; POST never retried | bz-market-data: Checklist; KP 2,8 | limit literal in code; unbounded wait or queue; a non-GET is retried |
| 4 | DONE (4, 4c, 4b) | dev-data | BZ-406a1 secret files per ADR 0002: credential read, `TokenStore` file impl | 2 | D3 | ~350 | no | file 0600, dir 0700, atomic replace; corrupt, wider permissions or unreadable = login required; expiry via Clock | bz-security: Checklist (done means); KP 1,4 | world-readable or non-atomic write; contents logged; expired token returned |
| 5 | DONE | dev-core | HUMAN-ONLY CLI `set-secret <name>` (allow-listed names, hidden input), fix Keychain comment in `.env.example` | 4, O1b | D4 | ~170 | no | no terminal or empty input = refused, old value kept; value never in argv, output or logs | bz-security: Checklist (done means); KP 1 | value accepted as an argument; echoed; arbitrary file name allowed |
| 6 | DONE (6a, 6) | dev-data | BZ-406a2 login URL and token exchange (checksum with `sha2`), state machine | 3, 4 | D5 | ~300 | no | exchange or save fails: stays logged out, no partial token; request token single use | bz-security: Checklist (done means); KP 1,4 | request token, secret or access token logged; logged-in state before save succeeds; wall-clock expiry |
| 7 | DONE (7, 7b start-up wiring) | dev-api | BZ-406b `server/src/routes/kite.rs`: exempt callback `/api/v1/kite/callback`, session login-url and status | 6 | D6 | ~300 | no | callback replay, missing or unexpected state = 400 without side effect; status carries no token | bz-web-api: Checklist; bz-security: Checklist (done means) | a second exempt path; callback accepts a login the app did not start; token or upstream body in a response |
| 8 | DONE (8a quotes, 8b margins) | dev-data | BZ-410 `kite/{quote,margins}.rs` implementing `QuoteSource`, `MarginSource` | 3, 6 | D7 | ~330 | yes | missing quote, circuit or time = Unknown; stale carries age; batch cap from config; margins fail = Unknown | bz-market-data: Checklist; RG; KP 4,8 | missing field becomes 0 or last value; f64 rupees; fetch time used as quote time |
| 9 | PARTLY (12-16): 9a, 9a1, 9a1h, 9a2, 9b0, 9b merged; 9b2 PR 369 approved, waits SEC-369-1/-2; 9a3 ready; 9 (CLI) left, real use needs O17, O18 | dev-data | BZ-408 instrument refresh and HUMAN-ONLY CLI; keeps dated snapshots | 3, 6 | D8 | ~250 | no | partial or invalid download keeps old master; size cap (closes QUAN-33-3, SEC-33-2, CR-34-4) | bz-market-data: Checklist; KP 1,2 | master replaced before full parse; earlier snapshot deleted; no cap |
| 10 | DONE (10a1-10a, 10b1, 10b4, 10b, 10b2a, 10b2b, 10b3, 10b5 #367); real use needs O13, O16 | dev-data | BZ-407 historical candles into `CandleSink`, gap report, HUMAN-RUN CLI and recipe (justfile line needs owner OK) | 3, 6, O6, O13 | D9 | ~390 | no | span and rate limits from config; resume without duplicates; gap reported, never filled; unclosed bar dropped | bz-market-data: Checklist; KP 1,2,4 | look-ahead or partial bar stored; partial chunk committed; no gap report |
| 11 | PARTLY (12-16): 11a1, 11a2, 11b0a, 11b0d, 11b0e, 11b0b, 11b0 (#354) merged; 11b (CLI) left | dev-data | BZ-409a official bhavcopy download, parse, HUMAN-ONLY CLI | 2, O13 | D10 | ~350 | no | zip and row bounds; unknown column or date mismatch = error; nothing partial | bz-market-data: Checklist; KP 1,2 | URL not from `data.toml`; unbounded unzip; rows skipped silently |
| 12 | NOT STARTED | dev-data | BZ-409b F&O ban list | 11 | D11 | ~220 | yes | unavailable or older than the config age = Unavailable; empty-but-valid differs from missing | bz-market-data: Checklist; RG; KP 4 | missing list read as empty; yesterday's list served as today's |
| 13 | DONE (F9E 13a #265, 13b #268) | dev-backtest | TS-F9-2 as-of lot/tick lookup, plus the history rule O2 chooses (A: dated sourced rate sets) | O2 | E2 | ~350 | no | latest snapshot at or before trade date, else typed error; a date with no rate set = error in strict mode | bz-backtest-risk: Checklist; KP 4,8 | today's lot, tick or rate silently applied to the past; rate row without `source` and `verified_on`; invented rate values |
| 14 | PARTLY (12-16): F9E 14a #264, 14b #280 merged; 14c, 14d left | dev-backtest | BZ-104 `store/src/backtest_repo.rs` and migration (run, params, data range, cost basis, folds, verdict) | S10-2 | E1 | ~350 | no | all-or-nothing write; no row = no evidence | bz-backtest-risk: Checklist; KP 1,2 | run stored without provenance; half run visible; approximate costs not marked |
| 15 | PARTLY (12-16): F9E 15a1-15a6, 15a4a, 15b0, 15b0a-d merged; 15a, 15b0e, 15b1, 15b2 left | dev-backtest | BZ-105a HUMAN-ONLY CLI `backtest`: run and persist, fixtures only in tests | 13, 14 | E3 | ~380 | no | gap or missing rate = run fails naming it; cancel leaves nothing | bz-backtest-risk: Checklist; bz-quant: Done checklist | look-ahead; parameters tuned on out-of-sample; tests read `data/` |
| 16 | NOT STARTED (F9E 16a, 16a2, 16b1, 16b2) | dev-backtest | BZ-105b walk-forward verdict persisted, owner report | 15 | E4 | ~300 | no | too few folds or pooled trades = fail with the missing number | bz-backtest-risk: Checklist; KP 4,5 | threshold literal; fewer than `min_folds` passes; report hides sample size or cost basis |
| 17 | PARTLY (12-16): F9E 17a, 17a2 merged; 17a3, 17b1, 17b2 left (17c1/17c2 if P6/P8) | dev-backtest | `EvidenceSource` adapter (pooled or per-instrument per slice 0) | 0, 16 | E5 | ~250 | yes | none, stale (params or strategy version changed) or unreadable = None | bz-backtest-risk: Checklist; RG; KP 4 | evidence from other params served; in-sample figures used; approximate-cost run counted unless O2 = B |
| 18 | NOT STARTED (18a, 18b) | dev-execution | quote feed: poll held and pending symbols, `Driver::on_tick` for every tick, `MarkSource`, alarm for square-off still working after due (RISK-142-2) | 8, S10-5, O8 | A9 | ~390 | yes | poll fails or stale: no tick, alarm after bound; symbol set bounded; restart resubscribes held symbols | bz-execution: Done checklist; RG; KP 1,2,7 | no wiring test through the real `PaperExecutor`; stale quote fed as a tick; ticks dropped or conflated before the executor |
| 19 | NOT STARTED (19a, 19b) | dev-execution | portfolio snapshot a: positions, kill switch, entry and order counts | 1, S10-4 | A3 | ~350 | yes | any read fails = whole snapshot Unknown; one consistent read; counts from stored orders, survive restart | bz-execution: Done checklist; RG; KP 4,5 | counter reset on restart; pending orders ignored; default zero on error; counts reset by a paper session switch (P7, F10 record hard condition, plan F10-slice10 AC-41 `cooloff_survives_session_switch`) |
| 20 | NOT STARTED | dev-execution | snapshot b: day and week P&L across sessions, equity mtm, marks, losses, realised, starting cash, charges buffer | 19 | A4 | ~390 | yes | missing mark or ledger error = Unknown; week from IST calendar; session switch does not reset loss limits | bz-execution: Done checklist; RG; KP 4,5,6 | P&L from active session only; second P&L formula instead of S10 `LedgerPnl`; money test checks one field |
| 21 | NOT STARTED (21a, 21b) | dev-execution | gate data inputs in a new unwired `GateContext`: freshness, ban, events G07, sector and returns G05, margin, instrument, mode | 8, 9, 10, 12, 20, O3, O4 | A5 | ~390 | yes | each source Unknown alone blocks its rule; placeholder or expired events or sector file = Unknown | bz-execution: Done checklist; RG; KP 4,5,8 | a favourable default; placeholder file treated as "no events"; refusal test without rule id |
| 22 | DEFERRED after M1 (Q194); needed before the first counting day (32 depends on it) | dev-data | daily refresh job after login: instruments, bars, bhavcopy, ban list, freshness record; CLI stays the fallback | 7, 9, 10, 11, 12 | D12 | ~300 | no | one source fails: others run, that one stays stale and visible; single flight; bounded retries | bz-market-data: Checklist; KP 1,2 | failed source stamped fresh; overlapping runs; job blocks server start |
| 23 | NOT STARTED | dev-quant | scanner source adapters (universe, candles, ban, evidence, events) | 0, 10, 12, 17, O5 | A6 | ~380 | no | unavailable source = scan reports why, no ideas; equities only | bz-quant: Done checklist; KP 4 | universe hardcoded; unclosed bar passed on; silent empty source |
| 24 | NOT STARTED (24a, 24b) | dev-quant | real `GateContextSource` and scheduled single-flight cached scan (first server-to-scanner link), architecture test | 20, 21, 23 | A7 | ~380 | yes | context fails = all blocked; scan has timeout and cancel; cache past age bound not served; RISK-152-5 | bz-quant: Done checklist; RG; KP 2,4 | stale cache shown as fresh; context read twice in one scan; non-equity reaches the gate |
| 25 | NOT STARTED | dev-api | `GET /api/v1/ideas` | 1, 24 | A8 | ~250 | yes | no scan or stale = unavailable with reason; blocked ideas have no qty or risk (RISK-162-7) | bz-web-api: Checklist; RG | blocked idea carries a quantity; money as JSON number; id changes without content change |
| 26 | NOT STARTED (26a, 26b) | dev-api | `POST` propose from idea id into the pipeline | 25, S10-5 | A10 | ~390 | yes | unknown, expired or changed idea = refused with reason; gate block = no approval; timeout after submit = report stored state | bz-web-api: Checklist; bz-security: Checklist (done means); RG | client price or qty accepted; handler reaches an executor; missing session, Origin or CSRF test |
| 27 | PARTLY (12-16): 27a, 27b1, 27b2a-c, 27b2, 27b3 merged; 27b4 (propose key) left | dev-api | CR-183-4: persisted Idempotency-Key replays every finished outcome | 26 | A11 | ~350 | yes | same key different body = conflict; no "nothing changed, retry" after `pending_approval`; keys survive restart, bounded by age | bz-web-api: Checklist; RG; KP 1,2 | any outcome path not logged and tested; duplicate approval after retry or restart; unbounded key store |
| 28 | NOT STARTED (28a, 28b) | dev-api | `ApprovalDto` risk_inr, stop, kind, price, low_evidence (RISK-144-2); `GET` orders; active session read-only | 1, 26, S10-8 | A12 | ~380 | yes | snapshot missing = approval shown not approvable; lists paged | bz-web-api: Checklist; RG; KP 2,5 | figure computed in the browser; DTO built with `..`; number instead of decimal string |
| 29 | NOT STARTED (29a, 29b) | dev-api | `GET` overview, account, positions | 20, 25 | A8b | ~350 | yes | any figure unknown = explicit unknown with reason and as_of | bz-web-api: Checklist; RG; KP 4 | unknown P&L shown as 0; second P&L formula; mark age omitted |
| 30 | NOT STARTED (30a, 30b) | dev-api | exit proposal route: reduce-only, qty at most held less pending exits, same approval path | 27, S10-5, O7 | A14 | ~350 | yes | position unknown = refuse; pending exit counted; kill switch and limiter treat exits per KP 7 | bz-execution: Done checklist; bz-web-api: Checklist; RG; KP 3,7 | exit can go short; client sets product; no test that G01 and G07 do not block a true exit |
| 31 | NOT STARTED (31a, 31b) | dev-execution | stop and target watch: alarm plus pre-filled pending exit (per O7) | 18, 30 | A15 | ~380 | yes | stale quote = "stop unwatched" alarm; one pending exit per position; re-armed after restart from the snapshot | bz-execution: Done checklist; RG; KP 2,4,7 | sells without approval; duplicate exits per tick; watch silently off |
| 32 | DEFERRED after M1 (Q194); counting days start only after it lands (O14) | dev-execution | trading-day health record for counting days (rule per O14) | 18, 22, O14 | A16 | ~300 | no | missing sample = day not counted; written from stored facts; holiday from calendar | bz-execution: Done checklist; KP 1,4,5 | gap day counted; record editable; threshold literal |
| 33 | NOT STARTED | dev-execution | SWITCH-ON: replace `ProdBase`, `UnavailableQuotes`, `NoBaseline` in runtime start; HTTP latch-refusal test (RISK-144-4); in-process end-to-end | 18-21, 23-31 (all parts), 41a/b, 43, 44, S10-3..S10-7, S10-BAD, combined T2 (S10 and data parts), O9, O12 (Q194; S10-8/9, 22, 32 deferred) | A17 | ~300 | yes | any source failing at start = server up, entries blocked with reason | bz-execution: Done checklist; RG; KP 3,4,5 | dispatched before S10 T2; any input still faked in production; e2e skips restart and audit verify |
| 34 | DONE 2026-11-28: parts 1-3 merged (#194, #196; fix #197; alarms #205) | dev-ui | kill switch engage and typed-phrase release, alarms banner (routes exist); reason input and RISK-194-3 hotkey, -4, -7, -10 moved to row 44 | O15; part 2 (release screen) also 42 | U1 | ~330 | yes | request fails = state shown unknown, re-read; kill reason rendered as text only (SEC-130-2) | bz-web-ui: Checklist; RG | optimistic "released"; release without phrase; engage hidden |
| 35 | PARTLY (12-16): 35a1, 35a2 merged; 35b left | dev-ui | ideas and overview. **35a** on demo data (45): every state (blocked, unavailable, stale, login required, unknown figure) laid out and tested. **35b** on generated types once 25 and 29 merge; demo provider removed for these screens | 35a: 45 (O15 answered: current look). 35b: 25, 29 | U2 | ~330 (a ~250, b ~150) | no | blocked, unavailable and stale states visible; "login required" | bz-web-ui: Checklist | hand-written API type; blocked idea shows size; disclaimer missing |
| 36 | NOT STARTED | dev-ui | review dialog onto propose and `/decision` (drops `paper-preview`, `/approve`). **36a** dialog on demo data with a fake server that can be told to delay, fail, expire or refuse. **36b** onto the real routes. Acceptance criteria AC36-1..7 below | 36a: 35a. 36b: 26, 28, 35b | U3 | ~350 (a ~250, b ~150) | yes | double click = one key and one request; expiry mid-click shown; unknown result = re-read | bz-web-ui: Checklist; RG | old endpoint left; client computes risk; new key on retry |
| 37 | NOT STARTED | dev-ui | approvals queue and orders screens; kill state and stop button inside the order dialog, Approve disabled while engaged or unknown (RISK-194-3). **37a** on demo data, **37b** on real routes. Acceptance criteria AC37-1..5 below | 37a: 36a. 37b: 28, 36b | U4 | ~390 (a ~280, b ~150) | yes | server time drives expiry; refusal shows rule | bz-web-ui: Checklist; RG | approve without paper label; client clock decides; unbounded polling |
| 38 | NOT STARTED (38a, 38b) | dev-ui | positions and exit screen, stop alarm. **38a** on demo data, **38b** on real routes | 38a: 37a. 38b: 29, 30, 37b | U5 | ~350 (a ~250, b ~150) | yes | unknown mark = no P&L figure; exit goes through review dialog | bz-web-ui: Checklist; RG | one-click sell; stale mark unlabelled; qty above sellable offered |
| 39 | DEFERRED after M1 (Q194) | dev-ui | connections screen (login, data ages, `verified_on`), delete mocks, provisional types and the demo data provider (45) | 7, 22, 38b | U6 | ~390 | no | stale or expired = banner with next step | bz-web-ui: Checklist | mock in production bundle; provisional type left |
| 40 | NOT STARTED | dev-core | BZ-413 owner runbook in `docs/` and README | 33, 39 | last | ~150 | no | every failure state has a next step; HUMAN-ONLY commands marked | bz-security: Checklist (done means) | documents a command that does not exist; wrong redirect URL |
| 41 | NOT STARTED (41a, 41b) | dev-execution | KILL-CANCEL (RISK-194-5 server gap; bz-execution kill switch): every engage path (button, breaker, later reconcile) cancels working non-reduce-only paper orders; cancel on the executor port, outcome written to the order row and audit; user-approved reduce_only exits and MIS square-off stay; update the UI panel copy in this slice or a named dev-ui follow-up | S10-5 | before 33 | ~300 | yes | cancel or its write fails = switch stays engaged, alarm, retried; tick racing the engage fills no entry; already engaged = cancel pass still safe to repeat; breaker trip cancels too | bz-execution: Done checklist; RG; KP 3,4,5 | reduce_only or square-off cancelled; entry fills after the latch is set; cancel failure silent; only the button path covered |
| 42 | DONE (#195) | dev-api | KILL-REASON (RISK-194-8): `StoreKillSwitch` in `server/runtime.rs` returns the stored reason via `kill_switch_get`, one read for state and reason, escaped by the DTO (SEC-130-2) | - | before 34 part 2 | ~80 | yes | stored released but latched = no reason (never the old release reason); read error = engaged, unreadable, no reason | RG; KP 4 | unreadable shown released; two reads that can disagree; unescaped reason |
| 43 | DONE (43a, 43c, 43b) | dev-execution | KILL-RELEASE-GUARD (RISK-196-1, RISK-196-4): `KillSwitch::engage` counts every engage (button, breaker, repeats that write no row); GET returns the count; release sends the count its dialog showed; compare and release in one pipeline actor step, 409 if it moved; UI sends it and disables Confirm on change, in the same PR so release never breaks | 42, part 2 (#196); one writer on pipeline.rs with 41 | before 33 | ~300 | yes | engage handled before a late release = stays engaged; missing or stale count = 409, nothing released; count from before a restart never matches; refused release never shows OFF | bz-execution: Done checklist; bz-web-api: Checklist; RG | count optional on the server; breaker or repeat engage not counted; check outside the actor; client retries a 409 release by itself |
| 45 | DONE (45a #219, 45b, 45c #233, 45d, 45e #239) | dev-ui | DEMO-DATA: dev-only demo provider for `web/` with invented, fixed demo values (the research dataset is not in the repo; owner 2026-11-27 "DEMO fixtures"; no sample backtest trades): ideas (5 NSE stocks), overview, approvals, kill switch, alarms, in the shapes the planned routes will return (positions and orders list come with 37a/38a); a DEMO banner on every screen; a switch that makes it slow, fail, go stale or expire; `pnpm dev:demo` (dev server only, no real server) | 34 part 2 (#196) | U1b | ~560 in 2 PRs | no | demo data reachable only in dev builds; every figure labelled DEMO; fixture values come from the stored files, never computed in the browser | bz-web-ui: Checklist | demo provider in the production bundle; a demo figure or trade shown without the DEMO label; money as JSON number; demo trades presented as paper results |
| 44 | DONE: real-browser check slice 50 run, fixes 51 merged (12-16). Was: (a) PR 208 (13db5f1); (b) b1 PR 210 (db5b26d), b2 hotkey PR 211 (e80a1a4), b3 pinned bar PR 212. RISK-194-4 / AC44b-2 stay open until the real-browser pass. Left: SEC-208-1 log fix (Rust, separate slice, held for the kit upgrade); deferred CR-212-3, -4, RISK-212-6; owner question: short Engage-failed mark in the pinned bar? | dev-ui | KILL-UI follow-up: (a) optional engage reason, 500-byte cap (local branch feat/LIVE-s34-killswitch-ui-reason f7078dc, take only the reason part onto merged #196: EngageDialog, passing the reason in queries.ts and the panel, and the reason tests; keep the release dialog on develop; fix f7078dc, which disables Engage now for a too-long reason: engaging with a blank reason must stay possible), RISK-196-3 resend tests, RISK-196-5 unsaved-engage wording; (b) RISK-194-3 hotkey, RISK-194-4 compact stop and status always visible, RISK-194-7 stale reading shows UNKNOWN or its IST time, RISK-194-10 unreachable alert clears once the server answers; two PRs, a then b; also carry PR 205 deferred nits into the F13 record: CR-205-1 (unused contrast case), CR-205-2 (alarm types, covered by CI typecheck), CR-205-3 (alarm error boundary has no reset), RISK-205-5 (one frame of old no-alarms on remount); real-browser 320x568 check in T2; OWNER 2026-11-28: with a too-long reason, Engage now stays enabled and engages with a blank reason, and a warning says beforehand the typed reason will not be saved | part 2 (#196) | before 33 | ~390 per PR | yes | too-long reason never blocks engaging with a blank one; hotkey opens the confirm, never engages alone; old OFF never shown as current; session-ended latch kept | bz-web-ui: Checklist; RG | engage blocked by the reason input; one-key engage or any release hotkey; stale OFF; any of the five items dropped without a new target; SEC-208-1 follow-up (Rust, separate slice): stop logging the reason value in the engage log line in crates/server/src/routes/killswitch.rs, stored history already holds it |

#### Acceptance criteria for slices 36, 37 and 43 (from the plan checklist, agreed 2026-11-26)
The "controls that must be disabled" cases (late or early timer, clock step both ways, sleeping tab, paused offline
request, failed or running refetch, click-time recheck, queued mutation) are written here as requirements. Developers
build to these; a case that seems missing is a question back to the tech lead, not a guess. Plan review writes the same
for every other UI or live-path slice before it is dispatched.

Slice 36 (review dialog):
- AC36-1 Given the dialog is open, when Approve is clicked twice quickly, then one Idempotency-Key and one request are sent and Approve stays disabled until the answer.
- AC36-2 Given the approval expires (by server time) while the dialog is open, when Approve is clicked, then expiry is re-checked at click time, "expired" is shown and no request is sent.
- AC36-3 Given the request times out or the connection drops after sending, then the dialog says "result unknown", re-reads the stored state, and any retry reuses the same key.
- AC36-4 Given the tab slept or the computer clock stepped forward or back, when the tab wakes, then the countdown is recomputed from server time and the snapshot is re-read before Approve is enabled.
- AC36-5 Given a refetch is running or has failed, then Approve is disabled and the figures shown carry their age.
- AC36-6 Given a request was queued while offline, when the connection returns, then it is not sent by itself; the owner confirms again.
- AC36-7 Given the new dialog, then no code calls `paper-preview` or `/approve` (test).

Slice 37 (approvals queue and orders):
- AC37-1 Given the kill switch is engaged or unknown, then Approve is disabled with the reason; if it becomes engaged while the dialog is open, Approve disables by the next poll, and a click already sent is refused by the server and the refusal is shown.
- AC37-2 Given a countdown, then expiry is decided by server time; an early or late timer, a sleeping tab or a clock step never enables Approve for an expired item.
- AC37-3 Given polling, then it is bounded: paused while the tab is hidden, backs off after errors, and refetches once when the tab is visible again.
- AC37-4 Given a refusal, then the rule id and its text are shown.
- AC37-5 Given any approve control, then it carries the PAPER label.

Slice 43 (release guard):
- AC43-1 Given the dialog showed engage count N and another engage happens (button, breaker or repeat), when Confirm is sent with N, then the server answers 409, the switch stays engaged, and the dialog shows the new count with Confirm disabled until it is re-read.
- AC43-2 Given a refetch of the count is running or has failed, then Confirm is disabled.
- AC43-3 Given the server restarted after the dialog opened, then a count from before the restart never matches.
- AC43-4 Given a 409, then the client never retries the release by itself; a double click sends one request.
- AC43-5 Given a release queued while offline or in a sleeping tab, when the tab wakes, then it is not sent; the count is re-read first.

Slice 44 (kill switch UI follow-up; tech lead 2026-11-27, plan checklist cases):
- AC44a-1 Given a reason over 500 bytes, then the input says so, nothing is truncated silently, and engaging without a reason stays one click away.
- AC44a-2 Given the engage resend (RISK-196-3), when the second POST is held or fails or hits the 10 s limit, then the state stays UNKNOWN, Engage stays disabled, Release stays hidden, and a failure shows the engage error (tests hold and fail the second send).
- AC44a-3 Given engaged by the latch only (stored state off; RISK-196-5), then the dialog says the engage was not saved instead of showing no cause.
- AC44b-1 Given the hotkey, when pressed with any dialog open (including a review with an approve in flight), then it opens the engage confirm above that dialog; it never engages by itself and no hotkey releases. Hotkey: Ctrl+Shift+K, also while typing in a field (owner, 2026-11-28).
- AC44b-2 Given a long page, then the compact stop and the OFF/ENGAGED/UNKNOWN status stay visible (RISK-194-4). Owner, 2026-11-28: a slim pinned (sticky) top bar with status and stop button is approved; nothing else gets pinned; it must not cover figures or focused controls, checked narrow and at 720 px.
- AC44b-3 Given a reading older than the poll bound, a hung GET, a sleeping tab or a clock step, then status shows UNKNOWN or its IST read time, never a bare OFF as current (RISK-194-7); the age is decided from the last successful read, not from a timer.
- AC44b-4 Given the "cannot reach the server" alert, when a later probe or the kill-switch poll succeeds, then the alert clears; a session-ended latch stays (RISK-194-10).

T2 (tester, not a slice): (1) S10, before slice 33; (2) data and evidence (2-17, 22), before evidence is trusted; (3) whole app (18-40). Refusal tests assert the rule; money tests assert all moving fields.
Reviewers: code-reviewer every PR; others as `just review-plan` adds (risk-guardian on live-path rows, quant-reviewer on 0, 10-17, 23-24, security on 2, 4-7, 26-27).

### One dependency order (worktrees; lanes run in parallel, each lane in the listed order)
A wave is a rough parallel group; a slice starts only when its "depends on" rows are merged.

**One Rust lane (agreed 2026-11-26):** the four Rust columns below show dependency order only. One Rust developer works
at a time, taking the S10 column first, then the other Rust columns of the same wave. The UI lane runs alongside it.

| wave | S10 lane (strict, one dev-execution) | data lane (dev-data) | evidence (dev-backtest) | wiring (dev-execution, dev-quant, dev-api) | UI (dev-ui, alongside) |
|---|---|---|---|---|---|
| 1 | S10-0 (0a part 1 done) | 2 (done) | - | - | 34 parts 1-2 (done), 34 part 3 |
| 2 | S10-2, S10-3 | 3, 4, 5, 6 | 14 (after S10-2) | 0 (needs O2, O7), 1 | 44, 45 |
| 3 | S10-4 | 7, 8, 9 | 13, 15 | - | 35a, 36a |
| 4 | S10-5, S10-6, S10-7 (needs O10) | 10, 11, 12 | 16, 17 | 19, 20, 21 | 37a, 38a |
| 5 | S10-8, S10-9, then T2-1 | 22 | - | 18, 23, 24, 25, 29 | 35b |
| 6 | - | - | T2-2 | 26, 27, 28 | 36b, 37b |
| 7 | - | - | - | 30, 31, 32 | 38b, 39 |
| 8 | - | - | - | 33, 40, T2-3 | - |

Why the UI moves earlier: the screens, their states and the approval and kill-switch controls can be built and reviewed
on demo data now, so when the routes land only the thin "part b" wiring remains. Nothing on demo data can place or
approve a real paper order; the production fill rule (slice 33) is unchanged.

- **S10 next slice is 0** (`crates/paper/src` has no `cost_pool` or `pnl`; slice 1 merged as #182). Its PRs, split to fit 400 raw lines (#182 was 661, #183 434): 0a/0b (cost pools, then P&L), 2a/2b (migration and store, then ports and account), 3, 4a/4b (LedgerPnl and marks, then breaker and RISK-179-1), 5a/5b (actor command, then driver retry), 6, 7, 8a/8b (switch core, then guard deletion), 9 = 14 PRs. Each split re-states its parent row's reject-ifs.
- **All S10 rows plus T2-1 are needed before any production paper fill** (Part B rule).
- Split seams if a row passes 400: parser or library first, CLI second (9-11, 15); one data source per PR (21, 23). Tests always travel with their code.
- Shared files, one writer at a time: `server/src/runtime.rs` (S10-3, 6, 7, then 33); `runtime/driver.rs` (S10-4, 5, then 18, 31); `state.rs` and `routes/mod.rs` (7, 25, 29, 26, 28, 30); cli `lib.rs`/`main.rs` (S10-9, 5, 9-12, 15); `web/src/app/routes.tsx` (one dev-ui). Migration numbers are taken at branch time and merged in order (S10-2 = 0010 first; then 1, 14, 27, 32 as they land).
- New crates: only reqwest, wiremock, flate2, zip (approved 2026-11-21); one for hidden input needs O1b.
- Recommended (agreed 2026-11-26): one Rust developer plus one UI developer at a time (this limit ENDED 2026-11-29: no cap on agents; one heavy build at a time through the build queue), the S10 lane always first. Parallel Rust builds ran the owner's machine out of memory; the upgraded kit allows one heavy build at a time (`heavy_builds_at_once`), skips cargo for `web/**`-only changes and reuses passed steps across worktrees. Developers are continued while under `reuse_max_context`; a fresh one gets the earlier major findings.

### Estimates (agent tokens incl. reviews and fixes; manager sessions excluded)
| group | PRs | estimate | range |
|---|---|---|---|
| S10 remaining | 14 | 5.0M | 4.5-6.0M |
| Data and Kite (2-12, 22) | 12 | 3.4M | 2.9-4.2M |
| Evidence (13-17) | 5 | 1.9M | 1.5-2.6M |
| Wiring and routes (0, 1, 18-21, 23-33) | 17 | 6.2M | 5.3-7.5M |
| UI (34-39, 45; 35-38 split a/b) | 11 | 2.0M | 1.6-2.5M |
| Runbook (40) | 1 | 0.1M | 0.1M |
| T2 x3 | - | 0.75M | 0.6-1.0M |
| **Total Track A** | **60** | **~19.6M** | **16.5-23.7M** |

- Basis (recorded per PR all-in): money-path PRs 280-445k (S9, S9d, S9e, BZ-511, 521, 205); with contract or wording churn 600-640k (S9c, S10-1); pure slices 226-330k (F11); UI 100-160k (F13); one contract outlier 981k (BZ-404); T2 passes 80-300k.
- At the recorded 3-6M a day this is 4-7 full agent days, longer with waits on owner inputs. With one Rust lane the calendar time grows (Rust rows run in series); tokens stay about the same. The S10 lane (14 PRs in series) and then wiring are the critical path.
- Why it is far above "connect the screens": the gate fails closed and most of its inputs, the evidence chain and the exit path do not exist. Cheapest cuts: slice 22 (owner runs CLI daily, -0.3M), slice 32 (counting days judged by hand, -0.3M, weaker proof). Evidence, exits and S10 cannot be cut.

### Milestones
| milestone | contains | what the owner can do |
|---|---|---|
| M0 buildable without a Kite app | all S10; 2-6 and 8-12 on a mock server and fixtures; 13-17 on fixtures; wiring on fakes; UI on mocks | use kill switch UI; payload shapes stay unconfirmed |
| M0u every screen usable on demo data | 34, 44, 45, 35a-38a | click through ideas, review dialog, approvals, orders, positions and exit on DEMO data; review the look and wording early |
| needs the Kite app | real login (7), first real instrument, candle and quote fetch (8-10), real evidence run, any real-data check | a short owner smoke test; expect fixes |
| M1a ideas on real data, read-only | S10-0 to S10-4; 0-17; 19-21; 23-25; 29; 35 (~11M cumulative) | see ideas, blocked ones with the rule |
| M1 usable paper app | every non-deferred slice (all parts), 33, 40 and the whole-app T2 signed (Q194); estimate ~2027-01-22 (range 01-12 to 02-05) | the whole Goal loop |
| M1c paper days that count | after M1: 22 and 32 (O14) merged, T2-3 signed; first counting day ~2027-02-01; 40th ~2027-03-31 earliest, plan mid-April 2027 (needs O11 2027 holidays) | build the readiness record |

- A counting day (recommended): after M1; NSE trading day from the holiday calendar; server up with fresh quotes through the session; official data and Kite quotes only; no unresolved alarm; history checkpoint verifies; exits working. No back-dating; fixture, mock and test-session days never count.
- Downloaded history, sample backtests and demo data never count as counting days or closed paper trades, however realistic. They are for testing screens, trying strategies and backtests.
- 40 days and 50 closed trades take at least two months. 2027 holidays are needed before 2027-01-01.
- M1 can be correct and still show no tradable idea: a strategy that honestly fails the evidence bar stays blocked. Then paper trade count stays at zero; the fix is better research, never a looser bar without an owner decision.
- Slice 33 merges before T2-3; counting days start only after T2-3 signs off.

### Policy decisions (open ones block the slices named in "depends on")
| question | answer or recommendation | decided by |
|---|---|---|
| Evidence for G01 (O2) | open; see O2 | OWNER, after quant and market-strategist view |
| Pooled or per-instrument evidence | recommend the strategy-level pooled verdict (as `backtest.toml` says) for G01, with `low_evidence` label when the instrument's own sample is small | quant-reviewer and risk-guardian before slice 0; tell OWNER |
| Exits (O7) | recommend: every exit needs approval; stop breach raises an alarm and a pre-filled pending exit; no auto-sell; paper results then include reaction time | OWNER, risk-guardian |
| Overrides | none in M1: every refusal blocks (unless O2 = C) | tech lead |
| Events | scan display stays warn-only (decided 2026-11-24), but G07 still blocks without real events rows | already decided plus gate rule |
| Breaker engages kill switch | yes (owner, 2026-11-22) | closed |
| Quotes | polling within verified Kite limits; approval fetches a fresh quote for the age limit | tech lead |
| Secrets | files under `secrets/` per ADR 0002, not Keychain | closed |

### Owner inputs needed (asked once)
| id | input | recommendation | needed by |
|---|---|---|---|
| O1 | Kite Connect app: redirect URL `http://127.0.0.1:8787/api/v1/kite/callback` (NOT `/kite/callback` as the board and F3 plan say); historical data access; daily login | create week of 2026-11-30; check current Kite plan terms yourself; static IP only matters for live; run `just set-secret` only after slice 5 merges | real use of 7-10 |
| O1b | One small dependency for hidden secret input | approve `rpassword` (licence checked when added) | 5 |
| O2 | How G01 gets evidence. A: you supply dated, sourced historical charge rates for the backtest window and accept the as-of lot/tick rule. B: paper-only evidence using today's rates on history, labelled approximate, live stays strict (a loosening, needs a decision record). C: typed paper override, capped 3 a week (50 trades then take 17+ weeks) | A if the rates can be sourced from official circulars; otherwise B. Not C. With no lot/tick history before the first snapshot, A may still need a stated rule for older dates | 0, 13 |
| O3 | Real `config/events.toml` rows (RBI policy, budget, results dates) with source and `verified_on`, kept up to date | official exchange and RBI announcements; an expired file blocks | 21 |
| O4 | Sector map source for the exposure rule | the official NSE index constituent file with industry column | 21 |
| O5 | Universe in `watchlists.toml` with source and date | Nifty 50 first, add Bank Nifty names | 23 |
| O6 | Daily history length (now 3 years) | 6 years daily; keep 15-minute at 1 | 10 |
| O7 | Exit policy | as in Policy decisions | 0, 30 |
| O8 | Alarm when a due square-off is still working after N seconds (new `risk.toml` key) | 120 | 18 |
| O9 | Paper opening capital | the amount you would really start with, so sizing is realistic | 33 |
| O10 | Apply the HUMAN-ONLY edits in `.agents/owner-edits-history-checkpoint.md` | install the upgraded kit (`kit-upgrade-2026-11-26/`) first, then apply these edits, before S10-7 | S10-7 |
| O11 | NSE 2027 holidays and special sessions (recheck from 2026-12-10) | supply by 2026-12-20 | all use after 2026 |
| O12 | `risk.toml` walk-through (deferred 2026-11-25), including the source for the orders-per-minute limit | before slice 33 | 33 |
| O13 | Confirm `data.toml` unverified keys (NSE URLs, staleness, history) | check each against the archive once | 10, 11 |
| O14 | Counting-day definition | as in Milestones | 32 |
| O15 | Look of new screens and controls | say "follow the current look"; otherwise previews first (~150k, adds a pick step) | 34, 35, 37, 38 |

Live-only inputs (later, not now): live limits (recommend Rs 5,000 per order, Rs 10,000 per day, loss Rs 500 for two weeks), opt-in phrase and risk acknowledgement, readiness bar (40 days, 50 trades, expectancy above 0 after costs, profit factor at least 1.3, drawdown at most 10 percent, no open alarms), live scope (equity CNC and MIS), mode switch by human recipe only, static IP.

### Track L (LIVE, F14): separate, brief, re-planned before it starts (~3.5M)
Not part of the waves above. Order: L0 `BrokerApi` contract, ADR, F14 record; Kite orders in `crates/broker` behind `live-trading`; `LiveExecutor`; live-orders store and polling tracker; reconcile (mismatch engages kill switch); readiness report; `compose_live` and HUMAN-ONLY `go-live`; read-only `GET /api/v1/mode` and typed confirmation; mode UI; T2 on a fake broker.
Fixed rules: default build links no broker order code; mode never writable over HTTP; typed symbol and quantity per live approval; never resend an order, look it up by tag, unresolved Unknown engages the kill switch; equity only first; every Unknown evidence field refuses by name.

### Research lane (outside the app, owner-run; proposed 2026-11-26)
Not part of the waves or the token estimate; it touches no app code.
- Dataset: official NSE daily files (bhavcopy) for RELIANCE, HDFCBANK, INFY, HINDUNILVR, MARUTI, about one year, saved as
  Parquet (prices as published, not adjusted for splits or bonuses). Downloaded by the owner with `fetch_nse_history.py`
  on his own computer (NSE refuses cloud machines). No TradingView.
- Sample backtest: `sample_backtest.py` (one example strategy, `sample_pullback_v1`), closed trades with estimated
  Zerodha delivery charges (O2 = B rule), results before and after charges. DuckDB batch queries in `queries.sql`.
- Uses: demo data for slice 45, trying strategy ideas and settings in parallel, sanity-checking the app's own backtest
  (F9, slices 13-17) against a second calculation.
- Never: G01 evidence (that comes from slices 13-17 on Kite history), counting days or closed paper trades for the readiness bar.
- Later, optional: a read-only Parquet export from the candle store (F12) so research and the app read the same bars.

### Feature record
No new record for Track A: slices update the F10, F11, F13, F9 (backtest, slices 13-17), F12 (candle writes) and F3 (data) records.

### Test plan
`LIVE-and-base-webapp-tests.md` by the tester for the three T2 passes. Existing BZ-206, BZ-412, BZ-510 intents fold into them.

### Security notes
Tokens and keys only through ADR 0002 files; no real broker or NSE call in tests; HUMAN-ONLY: `run`, `ui-dev`, `set-secret`, `refresh-instruments`, `import-bhavcopy`, `backtest`, `fetch-historical`, `history-checkpoint accept-current`, `paper-session new` and `resume`, later `go-live`. The Kite callback is the only new session-exempt route.

### Risks / open questions
- Evidence (O2) can stall the ideas path; S10, data lane and kill-switch UI continue without it.
- Real Kite and NSE payloads may differ from fixtures; budget one fix PR after the smoke test (inside the ranges).
- NSE URL templates were written from memory and archive access may refuse automated clients; if so, stop and ask, never scrape around it.
- Line estimates for PRs 182 and 183 were low (661 and 434). Money-path rows near 390 are the likely splits; each split adds ~150-250k.
- Nothing here shows any strategy is profitable.

### Owner answers 2026-11-25 (recorded by manager)
- O2 (verbatim): "if you are referring to zerodha rates? then its fine use the current ones, but if you are looking for older data, then we will some data provider like zerodha or tradingview for that". Manager reading: option B (current charge rates on history, paper only, labelled approximate, live stays strict, decision record needed). NOT yet confirmed: the question was about all charges (brokerage plus government and exchange levies), not only Zerodha's. Price history: Zerodha only (project.md bars TradingView data extraction). Confirm before slice 0.
- O7: every exit needs approval; stop breach raises an alarm and prepares the exit.
- O15: keep the current light premium look.
- Wave 1: NOT started (owner: "Not yet") at the time. Since then partly shipped: slice 2 (#186), slice 34 parts 1-2 (#194, #196), S10-0a part 1 (#185). Further dispatch still needs the owner's go-ahead.
- O2 CONFIRMED (owner: "im okay with this"): current charge rates on past trades, paper only, labelled approximate, live stays strict, decision record needed. Show backtest results before and after charges; pass/fail uses after charges; each new idea shows estimated buy and sell charges, net gain at target, total loss at stop.
- New preference (owner, verbatim): "I usually dont trade for 500rs gain ... i ll atleast focus > 3000 rs profit". Manager reading, not yet confirmed: focus on ideas whose net gain at target is above Rs 3,000. Open for tech lead: filter or label, configurable. Never raise size past risk limits or stretch a target to reach it. Conflicts with current risk.toml (25,000 per order, 25% position, paper cash 100,000, 1% risk): settle with O9 and O12.
- CONFIRMED (owner "yeah, lets do it", 2026-11-25), replaces the Rs 3,000 preference: minimum net gain at target Rs 1,000 per trade, after estimated buy and sell charges; adjustable in config. Paper cash 100,000 (also answers O9) and current risk.toml limits unchanged. An idea that cannot meet the minimum within the limits is "skip" with the reason; never raise size past limits or stretch a target. All other checks still apply. Tech lead: assign this to a slice (new config key needs owner approval at that PR).

---

## Part B: S10, position lots, realised P&L, paper sessions ("S10-n" = slice row n below)

The full plan (goal, acceptance criteria AC-1..AC-44, design, cost and charges, pre-mortem, policy decisions P1-P18, slice checklists) lives only in `.agents/plans/F10-slice10.md`; read it with `just plan F10-slice10 --slice <n>`. This part keeps the status and the rules other parts depend on (copy removed 2026-11-30: it had drifted).

- **S10-0..S10-7 (all parts), S10-BAD and the combined T2 S10 part are needed before any production paper fill (Q194; S10-8, S10-9 deferred after M1); no paper day counts until 32 lands after M1.**
- Order is strict, one Rust developer (dev-execution continued for 0, 2a-2d, 3-6, 8; dev-core for 1, 7, 9). Each part stays under 400 raw changed lines including tests.

| slice | status | what | depends on | est. lines | live path |
|---|---|---|---|---|---|
| 1 | DONE (#182) | rename to activity history / history checkpoint | - | 200 | no |
| 0 | DONE (#185, #201, #202) | pure cost pools and day/week P&L per session and shared | - | 300 (0a part 2 alone counted 882) | no |
| 2a | DONE (#217, #218) | session events table (migration 0010), first open writes its event linked to the audit row | 0 | 300 | yes |
| 2b | DONE (#222, #240, #246) | active session = latest event id; event/ledger mismatch = Corrupt | 2a | 280 | yes |
| 2c | DONE (#270, #272) | fill fields symbol, qty, product (migration 0011), P15 batch shape, SEC-201-2 | 2b | 340 | yes |
| 2d | DONE (#286; 2e #274, #276) | replay bounds at write (RISK-201-1, CR-201-1/4), exact amount parse (SEC-201-1) | 2c | 220 | yes |
| 3 | PARTLY (12-17): 3c #293, 3d #295, 3e #305, 3a #312, 3g #330, 3f #371, 3b #373 merged; 3h left (owner question on its split pending) | restore positions from pools; line cap P17; RISK-202-3 (re-split before dispatch) | 2d | 250+ | yes |
| 4 | NOT STARTED (4a, 4b; 4a checklist L9-L15 unanswered) | shared `LedgerPnl`, marks, breaker session payload, RISK-179-1; SEC-202-1 (read bound to design first) | 0, 3 | 390 | yes |
| 5 | NOT STARTED (5a, 5b) | paper outcome write-back to order rows | 4 | 380 | yes |
| 6 | NOT STARTED | startup reconcile of paper orders | 5 | 230 | yes |
| 7 | NOT STARTED (kept before M1, RG-194-1) | data-dir lock (server, accept-current) | 1, 6 | 170 | yes |
| 8 | DEFERRED after M1 (Q194) | switch core, `paper_session_refused`, event audit-link check (AC-42), RISK-202-3 on resume; delete reset guard | 4, 6 | 390 | yes |
| 9 | DEFERRED after M1 (Q194) | CLI `paper-session list/new/resume`, owner doc | 7, 8 | 280 | yes |
| BAD | NOT STARTED | S10-BAD (F10-slice10 line 109): needed with S10-0..7 before any production paper fill | 7 | - | yes |

## Part C: live trading (F14), after M1 and at least 40 paper trading days

Plan separately (tech lead + architect) before any work starts.

- Paper and live are both supported; `paper` stays the default; `live-trading` is never in `default`; mode is set server-side, never a UI toggle.
- F14 is a risk area: risk-guardian reviews, tester checks the order/approval/kill-switch paths only (fake broker, no live calls). Not overnight-buildable end to end: needs F3.
- Readiness bar (`bz-trading-discipline`, thresholds in `risk.toml [readiness]`, computed by `bazaar-cli readiness`, never self-declared):
  - `paper` -> `semi_auto`: >= 40 trading days and >= 50 closed paper trades, net expectancy > 0 after charges/slippage, PF >= 1.3, drawdown <= 10%, 0 hard-limit breaches or gate bypasses, kill-switch drills recorded, ADR + owner opt-in phrase.
  - `semi_auto` -> `auto`: >= 60 further trading days with >= 50 live trades, zero reconciliation mismatches in 20 sessions, SEBI retail-algo checklist (static IP, 2FA, Algo ID), owner opt-in + ADR.
- Gap: no feature builds `bazaar-cli readiness` yet; plan it with F14 (or a small F15) before any live enable.
- Estimate: remaining roadmap (F3..F14 not yet merged) was not totalled before; adding F14 (~1.2M) to the table sum of unfinished rows is a manager task via `just budget`.

| wave | id | ticket | what we are doing (plain English) | dev | size / lines | reviewers | depends | status |
|---|---|---|---|---|---|---|---|---|
| M2 | BZ-601 | `bazaar-cli readiness` (thresholds in risk.toml [readiness]; reads paper ledger + audit) | A command that reports whether paper trading results meet the bar to consider real money (days, trades, profit factor, drawdown). | dev-execution | M ~350 | RG, QR | BZ-204, BZ-591 | TODO |
| M2 | BZ-602 | `broker` crate behind `live-trading`: Kite order place/cancel via `Executor`, fake-broker tests only | The real-broker connector behind a build flag that is off by default; tested only with a fake broker. | dev-execution | M ~400 | RG, SEC, TEST, live | BZ-405, BZ-205 | TODO |
| M2 | BZ-603 | `broker`: order status + reconcile + mismatch halts | Broker order status tracking and reconciliation; any mismatch halts trading. | dev-execution | M ~400 | RG, SEC, TEST | BZ-602 | TODO |
| M2 | BZ-604 | server/UI show mode (read-only, server-side set); F14 T2 | Show the trading mode read-only in the UI/server (set on the server only); tester pass. | dev-api / tester | S + T2 | RG | BZ-603, BZ-509 | TODO |
| M2 | BZ-690 | OWNER: Kite live login, static IP decision, ADR, opt-in phrase | Owner: live Kite login, static IP decision, written decision record and opt-in phrase. | owner | - | - | - | BLOCKED(owner) |

---

## Part D: backlog (not scheduled)

### Wanted by the owner: BZ-520 "Live" screen, Tarang style (confirmed 2026-11-26; not scheduled yet)

- Reference: `previews/tarang-live.html`. Earlier owner choice (2026-11-22): add later, keep UI direction B as the base.
- Once slice 45 lands, a first version can be built and reviewed on demo data (still needs the planning step below).
- Scope: Post-demo screen. Safety changes: PAPER tag + permanent disclaimer, no "send to Zerodha" (paper approve via the BZ-504 dialog), evidence-quality label not "% confidence", gate rules passed not "votes", kill switch separate from pause, watchlist size not "every stock", self-hosted fonts. Plan with tech lead + market-strategist first.
- Safety changes to the reference: dev-ui
- Size: M, about 350 lines (dev-ui). Old dependencies BZ-509 (real data types, no mocks) and BZ-519 (scanner on real sources);
  the closest Part A rows appear to be slices 39 and 24 (not confirmed). Plan with tech lead and market-strategist first.

### Wanted by the owner: change risk settings in the UI (asked 2026-12-06, Q69; not scheduled yet)

- A settings screen to view and modify the risk limits, each with a plain-English explanation and a worked example in rupees.
- To settle in planning: today there is no route that edits settings, and hard maximums need an ADR and the owner's OK to raise. Proposed: UI edits stay within the hard maximums; mode (paper/live) is not editable; every change is confirmed and audited.
- Plan with tech lead, market-strategist (wording, examples), security and risk-guardian first. Size not estimated.

BZ-901 F15 AI assistant chat panel (advisory only) · BZ-902 F8b more strategies
**BZ-990 OWNER, deadline 2027-01-01 (not backlog): NSE 2027 holiday list.** Until supplied, any 2027 date is `OutOfRange` and the scanner/paper fail closed, so M1 breaks on the first trading day of 2027. Also the muhurat session row.

### Older tickets that Part A does not mention by id

Carried over from the 2026-11-21 ticket list with their old status. NOT checked: some were built under other names, others may be covered by a Part A slice.

- BZ-103 (TODO): F9 T2 tester pass + efficiency review
- BZ-207 (TODO): NEW: F10 s8a audit anchor: small `core::ports` anchor port + `verify_against_anchor` + store impl (SEC-96-2)
- BZ-205 (TODO): F10 s8b real `DecisionGate` adapter, `cli/tests/pipeline.rs` composition test (AC 8), architecture edges (AC 9), record -> done
- BZ-208 (TODO): NEW: set `breaker_engages_kill_switch` in `config/risk.toml` per owner answer (+ test of both values stays green)
- BZ-290 (BLOCKED(owner)): OWNER: decide `breaker_engages_kill_switch` (recommended true). Does NOT block the build: BZ-205 ships with the current default; only BZ-208 waits
- BZ-390 (BLOCKED(owner)): OWNER: confirm [scanner] values and risk.toml G12 min_adv_inr not looser than liquidity floor. Does NOT block 302/303 (UNVERIFIED defaults ship, F11 plan); it g
- BZ-303 (TODO): F11 step 4 size + gate + Why + recommendations + StaleDecisionDate guard. First caller of `risk::size`/`Gate`. **GateInputs decision made (F3 plan, last section
- BZ-304 (TODO): F11 T2 tester pass
- BZ-411 (OPTIONAL): F3 WebSocket ticker client + tick -> 1-minute candle. OPTIONAL for M1 (REST LTP polling is enough for paper)
- BZ-490 (BLOCKED(owner)): OWNER: Kite account, human login, human-run fetch (instruments, history for the universe, bhavcopy)
- BZ-506 (OPTIONAL): F13 wave-1 T2. Recommended: fold into BZ-510 (one T2 per feature, delivery-process 4); keep only if the owner wants an early gate
- BZ-514 (TODO): NEW: UI approvals queue + orders + positions/P&L screens (mock), approve/reject with TTL countdown
- BZ-515 (TODO): NEW: UI kill-switch control (state, engage, typed-phrase release, audit trail view) (mock)
- BZ-516 (TODO): NEW: UI connections/data-status page: Kite login state + "connect" link, data freshness, `verified_on` ages, stale banners (mock)
- BZ-518 (TODO): NEW: core `Symbol` type (moved out of BZ-509: core change, own PR)
- BZ-507 (TODO): F13 server: OpenAPI + `GET /ideas`, `GET /account` (read-only; ideas from the scan cache), dump `openapi.json` + CI drift check feeding `gen:api`
- BZ-512 (TODO): NEW: F13 server: orders/approvals routes (propose paper order -> queue; approve/reject; list). No "place order" route; session + CSRF + audit
- BZ-513 (TODO): NEW: F13 server: kill-switch routes (state, engage, release with phrase) + audit
- BZ-519 (TODO): NEW: scanner wiring on real sources: `CandleSource` universe loader (F12), `BanList` (BZ-409), `EvidenceSource` (BZ-104, empty = low_evidence), events placehold
- BZ-509 (TODO): swap provisional types for generated types, delete mocks (ideas, orders, approvals, account, kill switch, connections)
- BZ-508 (OPTIONAL): F13 server: WebSocket hub. OPTIONAL for M1 (UI polls via TanStack Query)
- BZ-517 (OPTIONAL): NEW: UI WS client (reconnect, query invalidation, stale indicator)
- BZ-590 (BLOCKED(owner)): OWNER: visual sign-off via `just ui-dev`, copy and disclaimer wording
- BZ-591 (BLOCKED(owner)): OWNER: M1 acceptance session (`just run` on real data, >= 1 full trading day): login, scan, one paper order approved and filled, one rejected, kill-switch drill
