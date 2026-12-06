# Live trading plan (F14, Track L) - architect draft

Status: DRAFT for tech lead, risk-guardian and owner review. 2026-12-04, architect, at develop `3340509` (codemap date).
Planning only: no source, config, branch or PR. Nothing under `.agents/plans/` was changed; once approved, the tech lead copies
the slices into a new plan file (`.agents/plans/F14-live.md`) and the ADRs are written then.
Not investment advice. Nothing here shows that any strategy makes money. Starts only after M1 and at least 40 paper trading days (ROADMAP Part C).

Marking: **[OFFICIAL, read 2026-12-04]** = read on the official page today. **UNVERIFIED** = from memory, a handbook, a secondary
source, or an official page whose body could not be read. Every UNVERIFIED item is re-checked by the owner or manager before the slice that depends on it.

---

## 1. Current state and gaps

| area | today (from code and codemap) | gap for live |
|---|---|---|
| `crates/broker` | one doc line in `lib.rs`; feature `live-trading = []`; no deps | everything: Kite write client, `LiveExecutor`, read adapters for order book, trades, positions, holdings |
| `Executor` port (`crates/execution/src/executor.rs`) | only `place(&ApprovedOrder) -> ExecAck`; `ApprovedOrder` minted only by the pipeline (good, compile_fail test) | no `kind()`, `cancel`, lookup by tag, order book or positions read; `ExecError` has `Unknown` but no `SessionExpired`, `IpRejected`, `Network`, `BrokerRejected(reason)` classes |
| order state machine (`state.rs`) | `Approved, Sent, PartiallyFilled, Unknown, Filled, Rejected, Cancelled`; event `Lost` turns Sent into Unknown | no "Submitting" state committed (with audit) before the HTTP call; to check whether `Sent` is written before or after `place` returns (UNVERIFIED, tech lead to read `pipeline.rs`) |
| idempotency | UI side: one Idempotency-Key per dialog open (AC-361), propose returns the open intent (AC-364) | no broker `tag`, no unique tag index, no live-orders table |
| Kite client (`crates/data/src/kite/client.rs`) | allowlisted HTTPS GET only, no redirects, no proxy, no automatic retry, typed errors without bodies | no POST/DELETE; order writes belong in `crates/broker`, not in `data` |
| mode | `risk.toml [mode] execution_mode = "paper"`; startup refuses if pipeline and config modes differ; `prod_mode_evidence()` gives compliance, readiness, opt-in all `Known(false)` and live `Unknown` when the feature is built; the gate's G16 rule reports the mode; `ModeDto` exists | runtime wires `PaperExecutor` whatever the mode says. Needed: a single `LiveUnlock` check, `compose_live` under `cfg(feature = "live-trading")`, a HUMAN-ONLY `go-live`, and a startup refusal (or downgrade to paper with a banner) when the mode is not paper but the unlock fails |
| compliance | `config/compliance.toml` is a placeholder (`placeholder = true`) | loader with the item rules from `bz-security` `sebi-algo-compliance.md` section 4 |
| readiness | none (BZ-601 TODO) | `bazaar-cli readiness` from the paper ledger and audit, thresholds in `risk.toml [readiness]` |
| risk limits | `max_orders_per_minute = 4`, `max_orders_per_day = 12`, `max_notional_per_order_inr = "25000"`, all marked unverified | separate first-live limits (owner input), confirmed and dated |
| kill switch | persisted latch, release count (slice 43), cancel pass (slice 41) planned for paper | the cancel pass must also cancel working live entries at the broker, with bounded retries and an alarm on failure |
| exits | O7: every exit needs approval; stop breach raises an alarm and a pre-filled exit. CNC exit route is Part A work | app-managed stops do nothing while the Mac sleeps; broker-side stop (GTT) is an open owner question (Q4) |
| prerequisites not yet done | F3 real data, S10 rows 2a-9 and T2, slices 26, 28, 30, 33, 36-38, 41, 43, M1, 40 paper days | all block the live build's first real order (not the fake-broker build work) |

Pipeline shutdown drain was deferred to "F14 L0" (LIVE plan design notes): it is slice L1 below.

---

## 2. Official broker API behaviour and Indian rules

### 2.1 Kite Connect orders, [OFFICIAL, read 2026-12-04] https://kite.trade/docs/connect/v3/orders/
- Place: `POST /orders/:variety` returns `order_id`. The page says success "does not imply its successful execution": status must be tracked after.
- Varieties `regular, amo, co, iceberg, auction`; validity `DAY, IOC, TTL` (`validity_ttl` in minutes).
- `tag`: optional, "alphanumeric, max 20 chars". No other rule stated. Orders echo it; this is our only idempotency handle.
- `market_protection`: above 0 up to 100, or `-1` for automatic; only for MARKET and SL-M; it turns a market order into a limit order; orders outside the exchange price-protection (LPP) limits "may be rejected". The page does NOT say an order without protection is rejected (the handbook says it is: UNVERIFIED).
- `autoslice` (default false) splits orders above the freeze quantity into up to 10 slices; the reply becomes an array of ids and error objects. We keep it off.
- Statuses: end states `COMPLETE, REJECTED, CANCELLED, OPEN`; interim `PUT ORDER REQ RECEIVED, VALIDATION PENDING, OPEN PENDING, MODIFY VALIDATION PENDING, MODIFY PENDING, TRIGGER PENDING, CANCEL PENDING, AMO REQ RECEIVED`; the history example also shows `MODIFIED`. Rule for us: any status string we do not know = still working, never filled.
- No idempotency: `guid` is described as an "unusable request id to avoid order duplication". So a lost reply can only be resolved by looking up our tag in the order book.
- Modify `PUT /orders/:variety/:order_id`; cancel `DELETE /orders/:variety/:order_id` while open or pending.
- Reads: `GET /orders` (day's book), `GET /orders/:order_id` (history), `GET /trades`, `GET /orders/:order_id/trades`.
- The orders page says nothing about static IP or exchange algo tags.

### 2.2 Kite errors and limits, [OFFICIAL, read 2026-12-04] https://kite.trade/docs/connect/v3/exceptions/
- `error_type`: `TokenException` (session expired, log in again), `UserException`, `OrderException`, `InputException`, `MarginException`, `HoldingException`, `NetworkException` (API could not reach the OMS), `DataException` (could not read the OMS reply), `GeneralException`.
- HTTP: 400, 403 (session expired), 404, 405, 410, 429 (rate limit), 500, 502 (OMS down), 503, 504.
- Rate limits: quote 1 req/s, historical 3 req/s, order placement 10 req/s, all other 10 req/s.
- Order limits: 400 orders/min, 10 orders/s, 5,000 orders/day per user or API key across segments, 25 modifications per order.
- Bazaar's own caps (4/min, 12/day) stay far below; first-live caps lower still (Q5).

### 2.3 Static IP, [OFFICIAL, read 2026-12-04] https://support.zerodha.com/category/trading-and-markets/general-kite/kite-api/articles/static-ip
- From 1 April 2026 a static IP is required for "all API-based order placement as per NSE/SEBI algorithmic trading regulations".
- Market data streaming and read-only APIs (order book, positions) work from any IP.
- One primary IP required, one optional secondary (two at most); "Exchange rules allow just one modification per calendar week"; whitelisting asks the user to confirm the IPs are used only by them or immediate family. The page shows no last-updated date.
- UNVERIFIED: whether modify and cancel also need the whitelisted IP (the page says "order placement"; the handbook says place, modify and cancel). Design assumes they do: exits and cancels go out from the same Mac and IP as entries.
- UNVERIFIED: the exact error a non-whitelisted IP gets (needed to map it to `IpRejected` and engage the kill switch). Fixture from a real reply is impossible for agents; owner asks Zerodha or checks the forum's official replies.

### 2.4 SEBI and exchanges
- SEBI circular "Safer participation of retail investors in Algorithmic trading", 4 Feb 2025, SEBI/HO/MIRSD/MIRSD-PoD/P/CIR/2025/0000013: https://www.sebi.gov.in/legal/circulars/feb-2025/safer-participation-of-retail-investors-in-algorithmic-trading_91614.html . Header [OFFICIAL, read 2026-12-04]; body NOT read (the PDF text could not be extracted here) -> requirements below are UNVERIFIED.
- Extension circular SEBI/HO/MIRSD/MIRSD-PoD/P/CIR/2025/132, 30 Sep 2025: https://www.sebi.gov.in/legal/circulars/sep-2025/extension-of-timeline-for-implementation-of-sebi-circular-dated-february-04-2025-on-safer-participation-of-retail-investors-in-algorithmic-trading-_96979.html . Header [OFFICIAL, read 2026-12-04]. "Fully mandatory from 1 April 2026" is from secondary press only: UNVERIFIED. Zerodha's static-IP page (2.3) is consistent with a 1 April 2026 start.
- UNVERIFIED (handbook and secondary sources, to re-read in the primary text): broker is the principal for API orders; no open APIs; client-specific API key with 2FA and daily login; about 10 orders/second per exchange per client as the line above which a strategy must be registered with its own Algo ID, with orders below it still tagged by the broker with a generic id; order-to-trade ratio changes reported for 2026; exchange circulars NSE/INVG/67858 (5 May 2025) and NSE/INVG/73992 (30 Apr 2026). A press report of a further deadline move "to August 1" was seen in search results but not opened: UNVERIFIED and possibly about a different rule.
- What this means for Bazaar, under any reading: a handful of human-approved orders a day sits far below any registration line; orders come only from the whitelisted static IP; daily interactive login, no stored password or TOTP seed, no unattended sessions; Bazaar never shares, sells or publishes strategies or signals; the audit chain supports, never replaces, the broker's records. Whether a self-coded personal client on a home Mac needs anything more (registration, Algo ID, hosting) is asked of Zerodha in writing (owner step O-L3).
- Also UNVERIFIED and needed before L3: Kite session expiry time (A1 in the LIVE plan says 06:00 IST next day), which Kite Connect plan allows orders, GTT API behaviour (if Q4 = B), and the broker's MIS auto square-off time (only if MIS is in scope).

---

## 3. Design

### 3.1 Principles (unchanged rules, restated as must-holds)
1. One pipeline: `Recommendation -> OrderIntent -> DecisionGate -> Approval (owner click) -> gate re-run with fresh quote -> SafetyGuard -> Executor`. Live differs only in the `Executor` wired in. No `if live` upstream.
2. No place-order endpoint. `POST /api/v1/approvals/{id}/decision` stays the only send trigger; propose takes an idea id and an Idempotency-Key only.
3. `live-trading` is never in `default`. The default build contains no broker order code (CI check: `cargo tree -e features` on the default build has no `bazaar-broker` with `live-trading`, plus a symbol check).
4. `paper` stays the default. Mode is set only in `risk.toml` by the owner through a HUMAN-ONLY recipe; never over HTTP, env var or CLI flag. A missing or unknown value is paper.
5. Fail closed: token expired, IP not verified, compliance stale, readiness missing, reconcile unresolved, quote stale, instrument master stale, clock unknown -> no live send.
6. Never resend. A send whose outcome is unknown is looked up by tag; only a new owner-approved intent may send again.

### 3.2 Components (modules touched, new ports and adapters)
| where | what | notes |
|---|---|---|
| `execution::executor` | `Executor` grows `kind() -> ExecutorKind {Paper, Live}`, `cancel(&BrokerOrderRef)`; new read port `BrokerBook` (`orders()`, `trades()`, `positions()`, `holdings()`, `find_by_tag(tag)`) | paper implements both from its own book, so the reconcile and kill-switch cancel code is the same for paper and live |
| `execution::state` | new `Submitting{tag}` state between `Approved` and `Sent` (or rename: decided in ADR); written with its audit row in one transaction before the HTTP call | restart in `Submitting` = Unknown, resolved by tag |
| `execution::reconcile` (new) | pure `reconcile(local, broker) -> Vec<Finding>`; actor step applies findings | read-only toward the broker; never places; cancel only of a confirmed duplicate if the owner opted in (default off) |
| `execution::tracker` (new) | polls `BrokerBook` while orders are working; feeds `FillHandler` | interval from config; stops when no working orders |
| `execution::live_unlock` (new) | `LiveUnlock::try_new(&Compliance, &ReadinessReport, &OptIn, &EgressCheck, &SessionOk) -> Result<LiveUnlock, Vec<LockedReason>>` | the only way to construct `LiveExecutor` |
| `store` | migration: `live_orders` (intent id, tag UNIQUE, broker order id, status, filled qty, avg price as TEXT decimal, last seen at), `live_fills` (broker trade id UNIQUE), `live_opt_in` (written only by the HUMAN-ONLY CLI) | live ledger kept apart from paper sessions; nothing mixes paper and live money |
| `broker` (feature `live-trading`) | `KiteOrdersClient` (POST/DELETE, host allowlist, no redirects, no proxy, per-call timeout, no retry), request builder, reply and error mapping, `KiteBook` (reads), `LiveExecutor` | fixtures in `fixtures/kite/` written from the docs; wiremock on 127.0.0.1 only |
| `core::config` | `compliance.toml` loader; `risk.toml [readiness]` and `[live_limits]`; `data.toml` Kite order limits with `source` and `verified_on` | values only from config |
| `cli` | `readiness` (BZ-601); HUMAN-ONLY `live-opt-in` (typed phrase in the terminal), `go-live`, `go-paper` | agents never run them |
| `server` | `compose_live` under cfg; read-only `GET /api/v1/mode` (mode, executor kind, lock reasons, session and egress state); live approval needs typed symbol and quantity | still binds 127.0.0.1; no new session-exempt route; no postback route (postbacks need a public HTTPS endpoint) |
| `web` | LIVE badge from the server field only (AC-363), lock-reasons panel, typed confirmation in the review dialog, live order state, reconcile alarms | no mode toggle in the UI |

Tag rule (ADR): `"BZ"` + 18 base32 characters derived from the intent id and a random per-database salt created by the migration, so a recreated database never reuses a tag the broker saw the same day. Same intent, same tag, always.

### 3.3 Main sequence (semi_auto, one entry)
```mermaid
sequenceDiagram
  participant UI as Browser (127.0.0.1)
  participant H as axum handler
  participant P as Pipeline actor
  participant G as DecisionGate
  participant S as SQLite (orders + audit)
  participant L as LiveExecutor
  participant K as Kite API
  UI->>H: POST /approvals/{id}/decision (Idempotency-Key, typed symbol + qty)
  H->>P: decide
  P->>P: unlock still valid? session? egress ok? reconcile clean for symbol?
  P->>G: re-run with fresh quote (age limit)
  G-->>P: pass | refuse (rule named)
  P->>S: Approved -> Submitting{tag} + audit (one transaction)
  P->>L: place(ApprovedOrder)
  L->>K: POST /orders/regular (LIMIT, DAY, CNC, tag), timeout, no retry
  K-->>L: order_id | error | nothing
  L-->>P: Ack | Rejected(reason) | RateLimited | SessionExpired | IpRejected | Unknown
  P->>S: Sent | Rejected | Unknown (+ audit)
  P-->>UI: result; Unknown => "checking with broker", never "retry"
  loop while working
    P->>K: GET /orders, GET /trades (tracker, bounded)
    P->>S: fills -> FillHandler -> live ledger + audit
  end
```

### 3.4 Order policy for the first live phase (pending owner answers)
LIMIT orders only (marketable limit at the fresh quote within a config band), validity DAY, product CNC, NSE equity, quantity under the freeze limit, `autoslice` off, no modify (cancel and re-propose instead). One working entry per symbol.

### 3.5 Data store and read/write pattern
SQLite only (project.md); the single-writer pipeline actor writes `live_orders`, `live_fills` and audit in one transaction per transition. The tracker and reconcile read the broker, then send findings to the actor; they never write directly. No new store.

---

## 4. Failure cases and reconciliation

| case | what happens | rule |
|---|---|---|
| timeout or no reply after send | `Unknown`; kill switch NOT engaged at once; immediate reconcile by tag | found -> adopt status; not found once the day's book is known complete -> `Rejected("not found at broker")`; still unresolved after N tries (config) -> engage kill switch + alarm. Never resend |
| `NetworkException`, `DataException`, 5xx, unparseable reply | same as timeout | the OMS may have the order |
| 429 | `RateLimited`: nothing was sent (UNVERIFIED that 429 means not accepted; treat as Unknown until the tag lookup says absent) | no auto retry |
| `TokenException` / 403 | block all sends, engage kill switch for entries, "login required"; reads continue only with a valid token | after login: reconcile before any send |
| IP not whitelisted | engage kill switch, plain message "orders refused: this network's address is not the registered one" | live stays locked until the egress check passes |
| `MarginException`, `HoldingException`, `InputException`, `OrderException` | `Rejected` with the broker reason, shown in plain words | no resubmission with changed parameters |
| partial fill | position = filled quantity, charges on the filled part; remainder follows DAY validity; kill switch cancels the remainder of entries | stop and exit sizes use filled quantity only |
| duplicate (double click, two tabs, retry, reload) | first decision wins; AC-361/364 keys; tag unique index makes a second send impossible for one intent | second request gets the stored result |
| restart or Mac sleep while `Submitting`/`Sent` | on start or wake: no sends until reconcile has run; pending approvals across sleep expire by `Clock` | `Submitting` without broker match follows the timeout row |
| broker order with our tag prefix but no local row (orphan) | audit `Orphan`, engage kill switch, alarm | owner acknowledges |
| position or holding mismatch (broker vs live ledger) for any symbol Bazaar has traded | engage kill switch, audit both views, block entries until owner acknowledges | CNC moves from positions to holdings after settlement: compare positions plus holdings. Manual trades by the owner in the same symbols cause mismatches (Q7) |
| broker RMS square-off, corporate action, auction | shows as mismatch or untagged trade | mismatch path; never auto-correct |
| stale data (quote over age limit, instrument master stale, order book older than limit) | gate refuses with the rule named; no send | same rules as paper |
| kill-switch cancel fails | stays engaged, alarm, bounded retries, each outcome audited (AC-412 extended to live) | reduce-only exits never cancelled |
| clock unknown or skew | no send | `Clock` trait |

Reconcile runs: at startup, after login, after wake, after every `Unknown`, and every N minutes (config) while orders are working or live positions exist. Steps: fetch orders, trades, positions, holdings; match local `Submitting/Sent/PartiallyFilled/Unknown` by tag (fall back to broker order id); adopt broker status and fills (trade id unique); flag orphans; compare net quantities per traded symbol; any finding other than "adopted" engages the kill switch. Reconcile never sends or modifies.

---

## 5. Readiness gates and rollback

| gate | passes when | checked by |
|---|---|---|
| R0 build ready | slices L0-L11 merged, F14 T2 on the fake broker signed off, risk-guardian APPROVE on each risk-path PR, CI builds and clippy-checks `--features live-trading`, default-build check green | tech lead, tester |
| R1 paper ready | M1 done; at least 40 paper trading days and 50 closed paper trades; net expectancy above 0 after charges; profit factor at least 1.3; drawdown at most 10 percent; no hard-limit breach or gate bypass; kill-switch drill recorded; all from `bazaar-cli readiness`, never typed by hand | `readiness` report + risk-guardian |
| R2 compliance | every `semi_auto` item in `compliance.toml` ok, with evidence, fresher than `max_age_days`: sources re-read, Zerodha's written answer, static IP registered and matching egress, daily login, order caps, kill drill, audit and reconcile, margin source, disclaimer, paper readiness, first-live limits | owner fills it; agents never set `ok = true` |
| R3 shadow week | live build running with the unlock refused for sends but reads on: login, order book, positions, holdings and reconcile against the owner's real account for 5 trading days with zero unexplained findings (no orders) | owner runs; tester reads logs |
| R4 first order | owner present, Mac on power and awake, market open, one Nifty 50 stock, 1 share or the smallest size under first-live limits, LIMIT CNC; reconcile clean before and after; sold the next session through the same approval flow | owner |
| R5 widen | 2 weeks under first-live limits with zero reconcile findings; then owner raises limits by editing `risk.toml` (ADR line) | owner + risk-guardian |

Rollback (any time, no confirmation needed for a downgrade):
1. Engage the kill switch (button or hotkey): entries stop, working live entries are cancelled at the broker, exits still allowed.
2. `go-paper` (HUMAN-ONLY) sets `execution_mode = "paper"` and restarts; the live executor is no longer built in.
3. Open live positions stay at Zerodha. Per Q6 they are either closed in the Kite app by the owner, or handled in an exits-only live state.
4. A restart or wake never upgrades the mode and never releases the kill switch.
5. Back up `data/` (SQLite with the audit chain) before the first live order and before each mode change.

---

## 6. Slices (tech lead finalises; each under 400 changed lines incl. tests; split at 500 per owner rule)

| id | what | crate / dev | est. lines | depends on | risk path |
|---|---|---|---|---|---|
| L0 | ADRs (live executor contract and tag rule; mode lock and `go-live`; static IP / egress check; live store and reconcile), F14 feature record, plan file, decisions.md lines | architect, tech lead | docs | owner answers Q1-Q4 | - |
| L1 | `Executor` grows `kind`, `cancel`; `BrokerBook` read port; `ExecError` classes; `Submitting` state; paper implements; pipeline shutdown drain | execution / dev-execution | 380 | S10 done, slice 41 | yes |
| L2 | migration `live_orders`, `live_fills`, `live_opt_in`, tag salt; repo port and SQLite adapter | store / dev-execution | 300 | L1 | yes |
| L3a | `KiteOrdersClient` POST/DELETE with allowlist, timeout, no retry, no redirects; error mapping incl. 403, 429, IP refusal (shape UNVERIFIED) | broker / dev-execution | 350 | L1; Q8 answers | yes |
| L3b | request builder (LIMIT, DAY, CNC, tag, market_protection when MARKET) and reply parsing; status map with unknown = working | broker | 300 | L3a | yes |
| L4 | `KiteBook` reads: orders, trades, positions, holdings, find by tag | broker | 330 | L3a | yes |
| L5 | `LiveExecutor` + scriptable `FakeBroker` (timeout-then-present, partial, reject, 429, 403, IP refusal, orphan) | broker + execution test support | 380 | L2, L3b, L4 | yes |
| L6 | tracker (bounded polling, fills to `FillHandler`, live ledger); live cancel pass for kill switch | execution | 380 | L5 | yes |
| L7 | reconcile (pure function + actor step), orphan and mismatch engage, owner acknowledge route | execution, server | 400 | L6 | yes |
| L8 | `bazaar-cli readiness` (BZ-601), `risk.toml [readiness]` | cli, paper / dev-execution or dev-core | 350 | S10-4, S10-5 | yes |
| L9 | `compliance.toml` loader, `LiveUnlock`, egress check (per Q1 answer), `compose_live` under cfg, startup refusal or downgrade, HUMAN-ONLY `live-opt-in`, `go-live`, `go-paper` recipes | core, execution, server, cli | 400 (likely split) | L5, L8 | yes |
| L10 | `GET /api/v1/mode` read-only; approval DTO mode (AC-363 already); typed symbol and quantity checked server-side for live approvals; OpenAPI | server / dev-api | 300 | L9, slices 26, 28 | yes |
| L11 | UI: LIVE badge, lock reasons, typed confirmation, live order and reconcile states | web / dev-ui | 350 | L10, slices 36-38 | yes |
| L12 | F14 T2 on the fake broker, kill drill script, owner runbook (`docs/live-runbook.md`) | tester, tech lead | T2 | L0-L11 | - |
| later | GTT broker-side stops (if Q4 = B), MIS, Kite order-update WebSocket, `auto` mode (separate opt-in) | - | - | R5 | yes |

Parallel lanes: L8 can start right after S10; L3a/L3b/L4 can run beside L2 once L1 merges; L11 can start on demo data after L10's DTO is fixed. Rough tokens: about 3.5M in total (ROADMAP Track L figure), about 250k per code slice including reviews; T2 about 400k.

---

## 7. NFRs and security

| NFR | target (config, not code) |
|---|---|
| send call timeout | a few seconds (config `data.toml`), no retry |
| tracker poll | every few seconds only while orders work; well under Kite's 10 req/s "other" limit |
| reconcile at start/login/wake | finishes before any send is allowed |
| own order caps | far below 10/s, 400/min, 5,000/day; first-live caps per Q5 |
| availability | owner present; Mac awake and on power during live market hours (a habit, not a guarantee) |

Security: trust boundaries are browser -> server (session, CSRF, 127.0.0.1) and server -> Kite (HTTPS allowlist). Sensitive data: API secret and daily token only through ADR 0002 files, never logged, never in audit or error text. Authz: single owner session; mode never writable over HTTP; opt-in only from the terminal. No public endpoint (no postbacks). Egress IP check must not send account data to third parties (Q1 sub-question). No third-party relay for orders.

---

## 8. Owner's own steps (plain words)

1. Keep paper trading until the readiness report says the bar is met (at least 40 trading days, 50 closed trades). Do not count research backtests.
2. Get a fixed (static) internet address for the Mac's connection from your internet provider, or tell us which other option you choose (Q1).
3. Put that address in the Kite Connect developer console (IP whitelist). You can change it only once a week.
4. Check that your Kite Connect plan allows placing orders through the API, and note the monthly cost.
5. Write to Zerodha support and keep their answer: is a self-written program on your own computer, placing a few orders a day that you approve one by one, allowed; does it need an Algo ID or registration; do cancel and modify also need the whitelisted address; what reply comes when the address is wrong.
6. Re-read the SEBI and NSE circulars listed in section 2.4 (or ask us to summarise a copy you download) and note the date.
7. Answer the questions in section 9.
8. Run the kill-switch drill and the shadow week (reads only, no orders).
9. Back up the `data` folder.
10. Run the live setup commands yourself (`live-opt-in`, `go-live`); agents never run them.
11. First real order: be at the Mac, market open, one share of one large stock, limit order. Sell it the next day through the app.
12. Every trading day: log in to Kite yourself. Do not buy or sell, in the Kite app, any stock Bazaar is holding.

---

## 9. Owner questions (options and recommendation)

| id | question | options | recommendation |
|---|---|---|---|
| Q1 | How do orders get a fixed internet address? | A: static IP from your home internet provider. B: a rented cloud server or tunnel that sends the orders. C: stay on paper | A. B moves orders off your Mac and needs a security redesign; never a third-party relay |
| Q2 | Order type for live | A: limit orders only, priced at the fresh quote. B: market orders with price protection | A. No surprise fills; no dependence on protection rules we have not verified |
| Q3 | What to trade first | A: delivery (CNC) stocks only. B: delivery plus intraday (MIS) | A. MIS adds the broker's own square-off and timing risk |
| Q4 | Stop-loss while live | A: alarm and a ready exit you approve (today's O7 rule); you stay at the Mac. B: also a broker-side stop (GTT) placed after each entry, with its own approval. C: app sells on its own | A for the first two weeks, then decide on B. C breaks O7 |
| Q5 | First-live limits | A: Rs 5,000 per order, Rs 10,000 per day, stop at Rs 500 loss, for two weeks (roadmap figure). B: your own figures | A |
| Q6 | After switching back to paper, what about open live positions? | A: you close them in the Kite app; Bazaar shows them read-only. B: Bazaar keeps an exits-only live state | A first (less code); B later if wanted |
| Q7 | Manual trading in the same Zerodha account | A: you do not trade Bazaar's stocks by hand while live; any mismatch stops entries. B: Bazaar ignores trades without its tag | A. B can hide a real mismatch |
| Q8 | Who asks Zerodha the written questions in step 5 | A: you, before slice L3a. B: skip and rely on docs | A |
| Q9 | Live capital Bazaar may use | A: a fixed amount in `risk.toml`, smaller than the account balance; sizing uses the lower of that and the broker's available margin. B: the whole balance | A |
| Q10 | Shadow week (reads only, 5 trading days) before the first order | A: yes. B: skip | A |

ADRs to write at L0 (numbers continue after 0003): live executor contract and tag rule; mode lock, opt-in and `go-live`; static IP and egress check (after Q1); live store and reconciliation. Each gets a line in `.agents/decisions.md`.
