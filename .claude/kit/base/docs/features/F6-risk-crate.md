# F6: Risk crate

Status: building (slices 0 to 10b done (10b in review); slice 11 next). Plan: `.agents/plans/F6-risk-crate.md`. Owner area: `crates/risk`, `config/risk.toml`.
Summary: deterministic DecisionGate, sizing, portfolio and behaviour rules, override engine in `crates/risk`; keys in `risk.toml`.
Decisions: owner 2026-11-19 (G08 = 2 losses, until end of session; max 3 positions; G17/G18/G19 approved; G14 cap 25%; No-rows loosenable only within `[hard_limits]` ceilings; sizing equity capped at starting cash); fail closed by type; gate classifies Entry/Exit/StopMove; one override-level table; `GatedIntent` mintable only in `gate.rs`; config hash = sha256 of file text. Skill G-table updated first (own commit) so reviewers check against it.
Known limits: G12, readiness bar, real audit/baseline/journal deferred; in-memory baseline loosens on restart until F10; inputs for G01/G06/G07/G15/X01/X03 reject until F3/F9/F10; keys not owner-decided earlier were owner confirmed per question (Q60-Q67 on 2026-12-05; Q68, Q70, Q72 on 2026-12-06; keys not asked individually are covered by the blanket answer Q69, 2026-12-06); file-level `verified_on` (2026-11-18) not bumped.
F10 handoff: snapshot built only from the journal (journal read failure = no snapshot = no order); G10 entry zone from the stored recommendation, not the request; gate re-run and expiry at approval via `evaluated_at` and config hash.
Deferred (slice 9, slice 11 / F10): `user_approval` bound to the intent digest; `live_trading_compiled` from build info (`cfg!`), not request data; auto-mode unlock inputs from the journal/evidence store; gate computes `notional_price = max(intent, live)` once for `size` and `g16`, and never calls `size` when `is_sizable` is false (option entries rejected until options sizing exists); F10 builds `orders_today`, `orders_last_minute`, `kill_switch` into the snapshot. Owner to confirm: kill switch lets reduce-only exits through (default behaviour per skill).
Slice 10b (audit sink): `audit.rs` has `AuditRecord` (rule ids, reason, note, config hash, intent digest, time from `Clock`), the `AuditSink` trait (`Ok(())` = acknowledged) and `write_acknowledged`, which returns an `AuditReceipt` (private constructor) only after the sink acknowledges; a sink error is returned, never swallowed. Slice 11b must require the receipt before minting a `GatedIntent` and test the ordering. The real sink is F10.
Deferred (slice 10 review): the override count update belongs to F10 (journal) and single use to slice 11b: the gate must bind the verdict with `GateVerdict::bound_to(IntentDigest::of(intent))`, write and acknowledge the audit record, and bump the count before the next `evaluate` (11b test: a sink that bumps the count makes a second override on the same intent fail; serialise evaluate, audit write and count update; RISK-55-4, SEC-55-3, CR-55-3). Rules that fail on a missing input must use `RuleResult::input_missing` (G05 does; slice 8 G07 and the rest must), or the override engine would treat them as real breaches (RISK-55-1).
Deferred: RISK-52-6 G05 return-series freshness (series end date within N sessions of `as_of`) belongs to the slice 11/F10 input contract; RISK-52-7 done in slice 1c (`[hard_limits] min_correlation_window_days` = 20, owner confirmed 2026-12-06 (Q69, blanket); loader refuses `exposure.correlation_window_days` below it); RISK-49-2 (same as RISK-50-1; G11 already uses the worst of live and intent price); RISK-51-11 (slice 11 gate carry-over: build `OptionKind` only via `from_instrument`; never call `size` when `is_sizable` is false; compute `notional_price = max(intent, live)` once for `size` and `g16`; `live_trading_compiled` from build info and `user_approval` bound to the intent digest; tests for each); RISK-50-1 gate passes one worst-case reference price to size, G02, G10, G11 (slices 5, 11); RISK-50-2 gate derives `overridden` from an accepted override in the same verdict, calls `size` itself, and F9 computes cost for the final qty (slices 10, 11); RISK-50-3 slices 8/9 reject above cash/margin and G16 notional and test a sized order passes, G14 counts a same-symbol position (slices 5, 8, 9); first-15-minute rule; the new hard ceilings are owner confirmed: G04b 3 (Q60, 2026-12-05), override caps 1 a day and 3 a week (Q65,
2026-12-05), orders/min 4 (Q69, 2026-12-06). Slice 1 values (`[hard_limits]` G05/G04a/override/orders-per-minute
ceilings, `max_orders_per_minute` 10 (owner set 4 on 2026-11-20), charges floor 20) were placeholders at that slice.
Still Owner actions: a cited broker order-rate source for orders/min (4 is an owner policy choice, not a broker or
SEBI figure), and deriving the charges floor (60, a stand-in) from charges.toml with the F9 cost model.

## Slice 0 config keys: loader bounds (inclusive; load error outside)

| Key | Default | Bound | Status |
|---|---|---|---|
| `limits.max_open_positions` (G04a) | 3 | 1..=20 | owner 2026-11-19 |
| `limits.max_total_open_risk_pct` (G04b) | 3 | (0,100], <= ceiling | owner confirmed 2026-12-05 (Q60) |
| `limits.max_weekly_loss_pct` (G19) | 6 | (0,100], <= ceiling, >= daily limit | owner 2026-11-19 |
| `limits.max_position_value_pct` (G14) | 25 | (0,100] | owner 2026-11-19 |
| `limits.on_daily_loss` (G03) | lockout_entries | enum, one value | existing policy |
| `hard_limits.max_total_open_risk_pct` / `max_weekly_loss_pct` | 3 / 6 | (0,100] | owner confirmed 2026-12-05 (Q60) / owner 2026-11-19 |
| `exposure.max_sector_pct` (G05) | 30 | (0,100] | owner confirmed 2026-12-05 (Q63) |
| `exposure.max_correlated_positions` | 2 | 1..=10 | owner confirmed 2026-12-05 (Q64) |
| `exposure.correlation_threshold` | 0.7 | (0,1] | owner confirmed 2026-12-06 (Q69, blanket) |
| `exposure.correlation_window_days` | 60 | 20..=250, >= `hard_limits.min_correlation_window_days` | owner confirmed 2026-12-06 (Q69, blanket) |
| `behaviour.cooloff_after_losses` (G08) | 2 | 1..=10, <= `hard_limits.max_cooloff_after_losses` (2) | owner 2026-11-19 |
| `behaviour.cooloff_until` | end_of_session | enum, one value | owner confirmed 2026-12-06 (Q68) |
| `behaviour.allow_stop_widening` (G09), `allow_averaging_down` (G11) | false | `true` refused | fixed by the G-table; loader refuses true |
| `behaviour.entry_zone_tolerance_bps` (G10) | 0 | 0..=50, <= `hard_limits.max_entry_zone_tolerance_bps` (0) | owner confirmed 2026-12-05 (Q67) |
| `behaviour.reentry_lockout_minutes` (G17) | 60 | 1..=480, >= `hard_limits.min_reentry_lockout_minutes` (60) | owner 2026-11-19 |
| `behaviour.max_new_entries_per_day` (G18) | 3 | 1..=20, <= `hard_limits.max_new_entries_per_day` (3) | owner 2026-11-19 |
| `hard_limits.max_cooloff_after_losses`, `max_new_entries_per_day`, `min_reentry_lockout_minutes`, `max_entry_zone_tolerance_bps` | 2, 3, 60, 0 | same ranges as the key they bound | ceilings equal defaults; changing one needs an ADR and the owner |

## Slice 1 config keys (inclusive bounds; load error outside; owner confirmed per question: Q60-Q67 on 2026-12-05, Q68/Q70/Q72 on 2026-12-06, the rest by the blanket answer Q69 on 2026-12-06, unless noted)

| Key | Default | Bound |
|---|---|---|
| `hard_limits.max_position_value_pct` (G14 ceiling) | 25 (owner) | (0,100]; limit <= ceiling |
| `hard_limits.max_sector_pct` (G05), `max_open_positions` (G04a) | 30, 3 | (0,100], 1..=20; limit <= ceiling |
| `limits.max_orders_per_minute` / `hard_limits.max_orders_per_minute` (G16) | 4 / 4 (owner-chosen 2026-11-20, owner confirmed 2026-12-06 (Q69, blanket)) | 1..=600; no cited broker source: owner action |
| `hard_limits.max_override_per_day` / `max_override_per_week` | 1 / 3 | 1..=10 / 1..=50 |
| `override.max_per_day` / `max_per_week` | 1 / 3 | same ranges, <= ceiling, week >= day |
| `override.size_factor` | 0.5 | 0 < x <= 1 |
| `override.confirm_delay_secs` | 10 | 1..=300 |
| `gate.evidence.min_oos_trades` (G01) | 30 | 1..=100000, >= `hard_limits.min_oos_trades` |
| `hard_limits.max_ban_list_age_hours` / `max_quote_age_secs` / `max_snapshot_age_secs` | 24 / 5 / 10 | 1..=48 / 1..=60 / 1..=300; limit <= ceiling |
| `hard_limits.latest_expiry_day_no_new_after_ist` | 13:30 | 09:15..=15:30 (also bounds `events.expiry_day_no_new_after_ist`); limit <= ceiling |
| `hard_limits.min_correlation_window_days` (slice 1c) | 20 | 20..=250 | owner confirmed 2026-12-06 (Q69, blanket) |
| `hard_limits.min_confirm_delay_secs` / `max_size_factor` / `min_oos_trades` | 10 / 0.5 / 30 | 1..=300 / (0,1] / 1..=100000; limit >= floor, <= ceiling |
| `gate.evidence.min_profit_factor`, `min_expectancy_r` | 1.3, 0.1 | >= 1, > 0; `require_walk_forward_pass = false` refused |
| `events.block_ban_list`, `block_results_days`, `block_policy_days` | true | `false` refused |
| `events.ban_list_max_age_hours` | 24 | 1..=48 |
| `events.expiry_day_no_new_after_ist`, `events_file` | "13:30", events.toml | `HH:MM`; relative path, no `..` |
| `data.max_quote_age_secs` (G15) | 5 | 1..=60 |
| `data.max_snapshot_age_secs` (RG-F6-15, own key) | 10 | 1..=300 |
| `options.allow_naked_short` (G13) | false | `true` refused |
| `limits.max_orders_per_day` / `max_notional_per_order_inr` (G16) + ceilings | 12 / 25000 | 1..=1000 / > 0; limit <= ceiling |
| `limits.min_charges_slippage_buffer` | 60 (rupees) | > 0; stand-in (owner confirmed 2026-12-06, Q69 blanket), derive from charges.toml with the F9 cost model; meaning (BZ-522, owner 2026-11-23): sizing assumes at least this much cost, allowance = `max(cost, floor)`; it never refuses a cheap order; floor <= 0 fails closed |
| `limits.cap_equity_at_starting_cash` | true | `false` refused (owner Q2) |

Slice 1b `[hard_limits]` (owner confirmed 2026-12-06, Q69 blanket): `max_ban_list_age_hours` 24, `max_quote_age_secs` 5, `max_snapshot_age_secs` 10, `latest_expiry_day_no_new_after_ist` 13:30, `min_confirm_delay_secs` 10, `max_size_factor` 0.5, `min_oos_trades` floor 30 (equals the G01 default), `min_correlation_window_days` floor 20 (added in 1c). A higher floor such as 40 is the owner's call (20 matches the loader minimum on purpose). Deferred: symlink and canonical-path check for `events_file` belongs to the events loader (F3/F10).

Ceilings for G05 and G04a sit at their defaults; changing any `[hard_limits]` value needs an ADR and the owner.
Test fixture `fixtures/config/risk.toml` gained the same sections with synthetic values.

## Slice 3 decisions
- X01 (market open), X02 (lot and tick) and X03 (margin) are not in the skill G-table. Their override level is **No** in `RuleId::override_level()`. Owner to confirm.
- G12 (liquidity) has no `RuleId` (outside F6).
- Keys without a baseline entry (quote and snapshot age, size factor, confirm delay, correlation, evidence, event flags) can be loosened within their ceilings or bounds mid-session until F10 persists a baseline for them.

## Slice 6: behaviour guards and baseline
- `rules/behaviour.rs`: G08, G09, G10, G11, G17, G18 as pure functions over `RuleCtx`, the classification and the snapshot. Entry-only rules pass for exits and stop moves; unknown state rejects entries; G09 rejects an unknown stored stop or unknown positions.
- G10 contract for F10: the entry zone (`EntryZone`) comes from the stored recommendation and the live price is a separate input; both `Tri`. Price must sit inside the zone widened by `entry_zone_tolerance_bps` on both sides (below the zone also rejects: conservative choice, owner to confirm).
- G11 needs `Position.avg_cost` (new `Tri` in the snapshot). More than one open row for a symbol, or an unknown average cost, rejects an add.
- G17: a losing-exit time later than now rejects (clock or journal fault). `PortfolioSnapshot::last_losing_exits` is the last losing exit per symbol, net of charges, however closed (stop, target or manual); F10 journal must supply it so (RISK-49-3).
- G11 takes the live price (`Tri<Decimal>`, unknown rejects an add) and judges the worse of live and `intent.price` against average cost (RISK-49-1).
- `GateConfig::rule_ctx` is `pub(crate)`; `baseline::rule_ctx` is the only public path (RISK-49-4). Slice 11 test: failing store gives Reject and no `GatedIntent`.
- Slice 5 contract (RISK-49-5): G02 sizes risk on the combined position (an add with a wider own stop raises aggregate risk, G09 sees only the new stop) or rejects; pyramiding in profit stays out of scope.
- `baseline.rs`: `LimitsBaseline` trait, `rule_ctx` (read error returns `Err`: the gate must Reject, never fall back to the file value), `FakeBaseline`, `MemoryBaseline` (tightens only; loosening next session with typed confirmation and persistence are F10). The `EffectiveLimits` digest in the verdict (RISK-48-4) stays with slice 11.

## Slice 7 (G05 sector and correlation, Soft)
- Equity from `sizing_equity(snapshot, limits)` and marks from `snapshot.marks` (no caller figures); sector cap compared unrounded; entry valued at `ref_price` = `max(intent.price, live price)` computed once by the gate and passed to `evaluate`.
- Correlation is side-aware: a held position counts when `s * cov > 0` (s = +1 same side, -1 opposite) and `cov^2 >= t^2 var_a var_b`. Positively correlated opposite-side pairs are hedges and are not counted. Owner to confirm: hedges are not counted.
- Returns too small to compare (squares round to 0) reject; a window below 2 rejects with its own message.

## Slice 8: input rules (G01, G06, G07, G15, X01, X03)
`rules/inputs.rs`; every input is `Tri` and Unknown rejects until F3/F9/F10 supply it. G06 needs a non-empty list fetched on the current IST date and under `ban_list_max_age_hours` old, trims names, and is always enforced (no off switch); G07 is always enforced and compares the expiry cutoff in IST. `DataInputs.inputs_as_of` is checked by G15 against `max_snapshot_age_secs`, so session, events, evidence and margin figures cannot be reused stale. `MarginInputs.qty` must equal the entry quantity (X03). G15 has no bar-age check (no config key). G01 Paper level is enforced by the override engine (slice 10). F3 must return Unknown, not an empty list, on a failed ban-list fetch. Slice size 739+ lines, owner-approved as one PR.
## Slice 5 (portfolio rules: G02, G04a, G04b, G14)
- `rules/portfolio.rs`: pure fns taking the gate's one `ref_price`. G02 = new risk + max(charges buffer, floor) + held risk of a same-side holding (stored stop) vs `max_risk_per_trade_pct`; G04b = new risk + risk of surviving positions; G14 = new qty at ref plus same-side holding at its mark. Stops in profit count as 0 risk; a flip drops the closed position. Unknown stop, risk price, mark, equity or buffer rejects entries. Tests are inline (need `pub(crate)` rule_ctx), not `tests/portfolio.rs`.
- Fix round (PR 56): G02/G04b take `risk_ref` (Buy `max(intent, live)`, Sell `min(intent, live)`), G14 keeps `ref_price = max`; the gate (slice 11) must compute both. Opposite holding leaves only when `exit_qty > 0`; G14 rejects mark <= 0 or duplicate marks; symbols compare trimmed, case-insensitive.
- Owner to confirm (CR-56-3): G02 adds the new order's charges allowance to the held risk of a same-side add.
- Symbols must reach the gate in canonical instrument-master form (RISK-56-5); gate test in slice 11.
- Deferred: slice 11/11b pass the charges buffer for the FINAL qty into G02 with a cost-grows-with-qty test (RISK-56-3, QR-56-5; below-floor is raised to the floor, `size` uses `max(cost, floor)` since BZ-522); slice 12 replays boundaries against shipped `config/risk.toml` (RISK-56-4); F10 validates marks at snapshot build.
- Deferred (slice 10b review): slice 11b gate must take `AuditReceipt` by value, compare its digest and config hash with the verdict, test that a failing sink mints no `GatedIntent`, and test a second write for the same `AcceptedOverride` is refused (RISK-58-2, CR-58-3, TS-58-1). `write_acknowledged` takes `&AcceptedOverride` because the gate still needs it to mint.

## Slice 5b (loss limits: G03, G19)
- Fix round (PR 59): G19 converts `as_of` to Asia/Kolkata before taking the Monday (RISK-59-1, CR-59-2, SEC-59-1); per-input "To pass" text, zero equity has its own message (CR-59-3, RISK-59-3); tests for flip/oversized exits at the limit, unknown equity, week change at midnight IST, future `week_start`, a consistent snapshot (RISK-59-2, CR-59-4, TS-59-1, TS-59-2, RISK-59-5). Doc: relies on G15 for snapshot freshness (RISK-59-4).
- Decision (tech lead, RISK-59-3): the base stays the post-loss equity, so real triggers are about -2.91% daily and -5.65% weekly at the shipped limits (stricter than nominal, never looser). CR-59-1: a loss exactly at the limit blocks; owner to confirm.
- `rules/loss_limits.rs`: `g03(ctx, cls, snap)`, `g19(ctx, cls, snap)`. P&L from the snapshot (net of charges, realised + unrealised); base `sizing_equity`; a loss AT the limit blocks (owner to confirm); entry-only, exits and stop moves pass; Hard rows. Unknown P&L, equity, `as_of` or week start returns `RuleResult::input_missing`. No price input, so no reference price.
- New snapshot field `week_start: Tri<NaiveDate>`: G19 requires it to be the IST Monday of `as_of`, else a stale week figure rejects (Monday reset). F10 must set it from the journal with the weekly P&L.

## Slice 11 (gate core: `gate.rs`)
- `Gate::new(&GateConfig, &dyn LimitsBaseline, &dyn Clock).evaluate(intent, snapshot, &GateInputs) -> Result<Evaluation, GateReject>`: rejects non-canonical symbols and an instrument mismatch before any clock or baseline read; a baseline read error is a Reject with no verdict; classifies once, runs all 22 rules in `EVALUATION_ORDER`, binds the verdict to the intent digest. The clock is read once: the same instant is `ctx.now` and the override `EvaluationClock`. No mint yet (slice 11b).
- Two reference prices (RISK-60-1): `ref_price` = max(intent, live) for notional rules (G14, G16, G05, G10); `risk_ref` = max for a Buy, min for a Sell, for G02 and G04b (and sizing in 11b). Both are on `Evaluation`.
- A non-canonical held symbol rejects entries only; exits and stop moves still evaluate (RISK-60-5). G05 freshness: series end within `MAX_RETURN_LAG_DAYS` (5 calendar days) of the snapshot date, date overflow fails closed. `limits_digest` is stable within a build and pinned by a golden test.
- Mode: from the file only; `live_trading_compiled()` is `cfg!(feature = "live-trading")`, a non-default `bazaar-risk` feature; approval is an intent digest.
- F10 handoff (RISK-60-2, RISK-60-6; owner decision 2026-11-20, deferred to F10/UI): Paper and live are both always supported and the UI switches between them. The paper/live choice is made server-side by the executor (session-bound, explicit confirmation) and is never a field the browser can send to the gate; derive `ModeEvidence.live` from the executor type. No F10 or UI PR is approved without it. Also forward `live-trading` from the server/cli crate to `bazaar-risk/live-trading`, and run CI with `cargo test -p bazaar-risk --features live-trading` so the compiled-in branch is tested. Kill-switch reduce-only behaviour remains owner-to-confirm.
- Deferred: CR-60-4 (decision pending); CR-60-7 (slice size, noted); slice 12 replays the -2.99/-3.00/-3.01% boundary against shipped `config/risk.toml`.

## Slice 11b (gate mint)

- `Gate::decide` sizes with `size_with_cost` (side-aware `risk_ref`), runs the override engine, writes the audit record, compares the receipt (digest, config hash) with the verdict, then mints `GatedIntent` (private fields, compile_fail doctests; a source scan proves only gate.rs builds it).
- New `CostModel` trait (F9 implements it) and `GateInputs.cost`; G02 and sizing use the cost of the FINAL quantity. Unknown cost rejects the entry.
- `Gate.used` (mutex set) enforces one override per intent digest; checked before the audit write, inserted after the receipt matches, so a failed sink or sizing does not burn it.
- Overridden orders mint `min(intent, reduced size + exit qty)`. Options are not sized (`NotSizable`).
- A live price off the tick grid makes sizing reject (fail closed).
- Deferred: canonical `limits_digest` (still pinned by a golden test only).
- Round 1 (PR 61): the gate also counts the overrides it accepted since `snapshot.as_of` toward the day and week caps (RISK-61-1; the lock spans count, audit write and insert on purpose), rejects an intent whose lot or tick differs from the instrument master (RISK-61-5), refuses a minted risk above the per-trade budget (RISK-61-6), and `CostModel` is `Send + Sync`. `ReceiptMismatch` and `Arithmetic` are unreachable by construction and untested.
- F10 handoff (RISK-61-2, SEC-61-1, CR-61-6, RISK-61-8): hold ONE long-lived `Gate` for the app lifetime (single use and the extra cap count are in memory); the real `AuditSink` must persist used intent digests and reject a duplicate, so the durable store is the final single-use check, and the journal-built snapshot must carry the day and week override counts. `ApprovedOrder` takes its venue (paper or live) from the executor, never from `GatedIntent` (which records no mode or venue).

## Slice 11c (properties and source scan)

- `crates/risk/tests/properties.rs`: proptests drive the real gate (snapshot knowns, side and stop side, ban list, held position, stop move, events, mode) for all-rules-run, plain messages ending with the rule id, Hard/No never overridable, determinism; an explicit catalogue table pins every override level (12 Hard/No, 5 open in G01-G16). `crates/risk/tests/source_scan.rs`: no Default on guarded types (multi-line derives handled), no bypass/skip_gate/force, no f64, no default live-trading, `GatedIntent` built only in gate.rs with private fields.
- Fixed in 11c: `GateVerdict::overridable()` now returns false when any failure is `input_missing` (regression test `verdict_overridable_ignores_input_missing`; `override_::evaluate` already refused it).

## Slice 12 (replay: `crates/risk/tests/replay.rs`)

- Replays the discipline scenarios through the public gate API under the shipped `config/risk.toml`, one fresh `Gate` per call: clean baseline passes every rule; two losses pause entries (exits pass, unknown fails closed); gap down through the stop blocks entries (G03) but never the exit; lockout boundary (59 min locked, 60 open, other symbol free, unknown journal fails closed) with the snapshot clock moved too; week cap until Monday and a stale `week_start` fails closed; one lot over the Rs 1,000 budget refused, not rounded (94 x 10 + 60 passes, 95 fails); a Sell that closes and reverses is an entry (G17, G08).
- Done: RISK-56-4 (boundaries replayed against shipped `config/risk.toml`). The day-cap boundary is replayed in `the_day_cap_boundary_is_replayed_against_the_shipped_three_percent`: Rs 2,912 passes, Rs 2,913 and Rs 3,000 block. The slice 11 deferral for -2.99/-3.00/-3.01% of starting cash is NOT claimed done here (no test of that exact figure).
- Round 1 (PR 63): side-aware stop in the `intent` helper and the reversal test asserts the exact failure set (CR-63-1); the snapshot `as_of` moves with the clock (CR-63-2); the restart test is documented as a determinism check, the lockout comes only from the snapshot (CR-63-3); RISK-63-1 comment on G11 removed in round 3 because G11 does not fire (the fixture's live price is Rs 100, not the Rs 50 mark).
- Round 2 (PR 63): the reversal test now asserts exactly {G08, G17}; X03 failed because the fixture's margin need was worked out for the order qty, not the 20 share entry part, and G05 because the held ABC had no mark (CR-63-5). The gap-down comment states the equity base (lower of start + realised and mark-to-market, capped at starting cash; CR-63-6). The day-cap boundary uses a journal-shaped snapshot: Rs 2,912 passes, Rs 2,913 blocks (RISK-63-3). G08 "to session end": still paused four hours later, released next session when the snapshot's counter is reset; the gate itself holds no day state (RISK-63-2).
- G08 "to session end" in the replay only pins that the gate holds no day state (the snapshot's counter decides). Deferred: the session-end reset belongs in the F10 journal test.
- Owner item: G03 cap base is current equity (lower-of, Q2); blocks at Rs 2,913 of 1,00,000; confirm vs day-opening equity.

## History

- 2026-12-06: owner confirmed the risk limits (Q60-Q67 on 2026-12-05, Q68/Q70/Q72 on 2026-12-06; keys not asked individually are covered by the blanket answer Q69, 2026-12-06); comments in `config/risk.toml` and statuses here updated, no value or key changed except the F10 ceilings, tightened to 900 s and 100 bps (Q72). This supersedes earlier "unverified" notes on config values. Still open: `max_orders_per_minute` has no broker/SEBI source; `min_charges_slippage_buffer` is a stand-in to derive from `charges.toml`; behaviour questions marked "owner to confirm" in these notes (not config values) are not covered. A settings screen with explanations is a roadmap request (Q69).
